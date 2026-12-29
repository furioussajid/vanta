//! In-game overlay. Either a click-through window drawn on the CPU a few times
//! a second, or text handed to RTSS, which can draw over exclusive fullscreen.
use crate::{config::*, frames, state::Live, tuner::Card, win::wide};
use ab_glyph::{Font as _, FontVec as Font, PxScale, ScaleFont, point};
use std::ptr::null_mut;
use tiny_skia::*;
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*};

type Rgb = [u8; 3];
struct Look { bg: [u8; 4], text: Rgb, dim: Rgb, accent: Rgb }
const HOT: Rgb = [255, 77, 90];
fn look(c: &Config) -> Look {
    let a = (c.overlay_opacity * 255.0) as u8;
    match c.theme {
        ThemeKind::Minimal => Look { bg: [8, 9, 11, a], text: [250, 250, 252], dim: [196, 199, 208], accent: c.accent },
        ThemeKind::Neon => Look { bg: [4, 7, 16, a], text: [244, 250, 255], dim: [168, 190, 220], accent: c.accent },
        ThemeKind::Glass => Look { bg: [40, 50, 78, (a as f32 * 0.72) as u8], text: [255, 255, 255], dim: [218, 226, 242], accent: c.accent },
    }
}

pub struct Overlay { hwnd: HWND, note: HWND, noted: bool, tune: HWND, card: Option<Card>, font: Font, bold: Font, slot: Option<usize>, shown: bool }

/// The library sizes text by line height; the rest of this file uses em size.
fn px(f: &Font, size: f32) -> PxScale { PxScale::from(size * f.height_unscaled() / f.units_per_em().unwrap_or(2048.0)) }

/// `s` is the overlay scale: every size below is in unscaled units.
struct Canvas<'a> { s: f32, px: Pixmap, font: &'a Font, bold: &'a Font }
impl Canvas<'_> {
    fn width(&self, s: &str, size: f32, bold: bool) -> f32 { let f = if bold { self.bold } else { self.font }; let f = f.as_scaled(px(f, size)); s.chars().map(|c| f.h_advance(f.glyph_id(c))).sum() }
    /// `y` is the text baseline. Returns the x position after the text.
    fn text(&mut self, t: &str, x: f32, y: f32, size: f32, bold: bool, col: Rgb) -> f32 {
        let s = self.s;
        // A soft dark edge keeps the words readable on bright scenes.
        for (dx, dy, a) in [(0.0, 1.2, 0.55), (0.9, 0.6, 0.35), (-0.9, 0.6, 0.35)] { self.glyphs(t, x * s + dx, y * s + dy, size * s, bold, [0, 0, 0], a); }
        self.glyphs(t, x * s, y * s, size * s, bold, col, 1.0) / s
    }
    #[allow(clippy::too_many_arguments)]
    fn glyphs(&mut self, t: &str, mut x: f32, y: f32, size: f32, bold: bool, col: Rgb, alpha: f32) -> f32 {
        let f = if bold { self.bold } else { self.font };
        let scale = px(f, size);
        let (w, h) = (self.px.width() as i32, self.px.height() as i32);
        let data = self.px.data_mut();
        for ch in t.chars() {
            let id = f.glyph_id(ch);
            if let Some(g) = f.outline_glyph(id.with_scale_and_position(scale, point(x, y))) {
                let o = g.px_bounds().min;
                g.draw(|gx, gy, cov| {
                    let (px, py) = (o.x as i32 + gx as i32, o.y as i32 + gy as i32);
                    if px < 0 || py < 0 || px >= w || py >= h { return; }
                    let d = &mut data[((py * w + px) * 4) as usize..][..4];
                    let a = (cov.clamp(0.0, 1.0) * alpha * 255.0) as u32;
                    for k in 0..3 { d[k] = ((col[k] as u32 * a + d[k] as u32 * (255 - a)) / 255) as u8; }
                    d[3] = (a + d[3] as u32 * (255 - a) / 255) as u8;
                });
            }
            x += f.as_scaled(scale).h_advance(id);
        }
        x
    }
    fn right(&mut self, t: &str, x: f32, y: f32, size: f32, bold: bool, col: Rgb) { let w = self.width(t, size, bold); self.text(t, x - w, y, size, bold, col); }
    fn bar(&mut self, x: f32, y: f32, w: f32, h: f32, col: [u8; 4]) {
        let s = self.s;
        if let Some(r) = Rect::from_xywh(x * s, y * s, w * s, h * s) { self.px.fill_rect(r, &paint(col), Transform::identity(), None); }
    }
    /// The same scale as the dial in the app: lit ticks for the value, faint ones for the rest.
    fn ticks(&mut self, x: f32, y: f32, w: f32, frac: f32, col: Rgb) {
        let n = (w / 5.0) as usize;
        for i in 0..n {
            let on = (i as f32) < (frac.clamp(0.0, 1.0) * n as f32).round();
            self.bar(x + i as f32 * 5.0, y - 10.0, 2.4, 10.0, if on { [col[0], col[1], col[2], 255] } else { [255, 255, 255, 52] });
        }
    }
    /// Dark behind the text, melting into the game on the inner side. No box, no border.
    fn scrim(&mut self, k: &Look, theme: ThemeKind, from_left: bool) {
        let (w, h, s) = (self.px.width() as f32, self.px.height() as f32, self.s);
        let c = |f: f32| Color::from_rgba8(k.bg[0], k.bg[1], k.bg[2], (k.bg[3] as f32 * f) as u8);
        let (a, b) = if from_left { (0.0, w) } else { (w, 0.0) };
        let stops = vec![GradientStop::new(0.0, c(0.92)), GradientStop::new(0.55, c(0.72)), GradientStop::new(1.0, c(if theme == ThemeKind::Glass { 0.45 } else { 0.0 }))];
        let Some(shader) = LinearGradient::new(Point::from_xy(a, 0.0), Point::from_xy(b, 0.0), stops, SpreadMode::Pad, Transform::identity()) else { return };
        let p = Paint { shader, anti_alias: true, ..Default::default() };
        let r = if theme == ThemeKind::Glass { 14.0 * s } else { 0.0 };
        if let Some(path) = rounded(w, h, r) { self.px.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None); }
        if theme == ThemeKind::Neon { let e = w / s - 3.0; self.bar(if from_left { 0.0 } else { e }, 0.0, 3.0, h / s, [k.accent[0], k.accent[1], k.accent[2], 255]); }
    }
    /// Frame times as a filled trace, newest on the right.
    fn trace(&mut self, v: &[f32], x: f32, y: f32, w: f32, h: f32, col: Rgb) {
        if v.len() < 2 { return; }
        let s = self.s;
        // Scale to the typical frame so stutters stand out at any frame rate.
        let mut sorted = v.to_vec();
        sorted.sort_by(f32::total_cmp);
        let top = (sorted[sorted.len() / 2] * 3.0).max(8.0);
        let at = |i: usize| ((x + w * i as f32 / (v.len() - 1) as f32) * s, (y + h - h * (v[i] / top).min(1.0)) * s);
        let (mut line, mut area) = (PathBuilder::new(), PathBuilder::new());
        area.move_to(x * s, (y + h) * s);
        for i in 0..v.len() { let (px, py) = at(i); if i == 0 { line.move_to(px, py) } else { line.line_to(px, py) } area.line_to(px, py); }
        area.line_to((x + w) * s, (y + h) * s);
        area.close();
        if let Some(p) = area.finish() { self.px.fill_path(&p, &paint([col[0], col[1], col[2], 56]), FillRule::Winding, Transform::identity(), None); }
        if let Some(p) = line.finish() { self.px.stroke_path(&p, &paint([col[0], col[1], col[2], 255]), &Stroke { width: 1.5 * s, line_join: LineJoin::Round, ..Default::default() }, Transform::identity(), None); }
    }
}
fn paint(c: [u8; 4]) -> Paint<'static> { let mut p = Paint { anti_alias: true, ..Default::default() }; p.set_color_rgba8(c[0], c[1], c[2], c[3]); p }

fn rounded(w: f32, h: f32, r: f32) -> Option<Path> {
    let mut b = PathBuilder::new();
    b.move_to(r, 0.0); b.line_to(w - r, 0.0); b.quad_to(w, 0.0, w, r); b.line_to(w, h - r); b.quad_to(w, h, w - r, h);
    b.line_to(r, h); b.quad_to(0.0, h, 0.0, h - r); b.line_to(0.0, r); b.quad_to(0.0, 0.0, r, 0.0); b.close();
    b.finish()
}

fn num(v: Option<f32>, unit: &str) -> String { v.map_or("--".into(), |v| format!("{v:.0}{unit}")) }
fn heat(t: Option<f32>, limit: f32, normal: Rgb) -> Rgb { match t { Some(t) if t >= limit => HOT, Some(t) if t >= limit - 8.0 => [255, 186, 64], _ => normal } }

/// Draws the overlay. Values that are not known are left out, not shown as dashes.
pub fn draw(c: &Config, l: &Live, font: &Font, bold: &Font) -> Pixmap {
    let (k, s, h) = (look(c), c.overlay_scale, &l.hw);
    let left = matches!(c.overlay_corner, Corner::TopLeft | Corner::BottomLeft);
    let live = l.fps > 0.0;
    let make = |w: f32, h: f32| { let mut cv = Canvas { s, px: Pixmap::new((w * s).ceil() as u32, (h * s).ceil() as u32).unwrap(), font, bold }; cv.scrim(&k, c.theme, left); cv };
    let deg = |t: Option<f32>| t.map(|t| format!("{t:.0}°"));
    let (cc, gc) = (heat(h.cpu_temp, c.cpu_alert, k.text), heat(h.gpu_temp, c.gpu_alert, k.text));

    if c.overlay_style != OverlayStyle::Full {
        // One line. Each item is a small name, a value and maybe a temperature.
        let more = c.overlay_style == OverlayStyle::Compact;
        let mut items: Vec<(&str, String, Option<(String, Rgb)>)> = vec![];
        if live && more && c.shows("1% low") && l.low1 > 0.0 { items.push(("1% low", format!("{:.0}", l.low1), None)); }
        if c.shows("CPU") { items.push(("CPU", format!("{:.0}%", h.cpu), deg(h.cpu_temp).map(|t| (t, cc)))); }
        if c.shows("GPU") && let Some(g) = h.gpu { items.push(("GPU", format!("{g:.0}%"), deg(h.gpu_temp).map(|t| (t, gc)))); }
        if more && c.shows("Ping") && let Some(p) = l.net.ping { items.push(("Ping", format!("{p:.0}"), None)); }
        // Measured first, on an empty canvas, so the strip is exactly as wide as its text.
        let probe = Canvas { s, px: Pixmap::new(1, 1).unwrap(), font, bold };
        let (pad, gap) = (14.0, 18.0);
        let mut w = pad;
        if live { w += probe.width(&format!("{:.0}", l.fps), 30.0, true) + 5.0 + probe.width("FPS", 12.0, false) + gap; }
        for (n, v, t) in &items { w += probe.width(n, 12.0, false) + 6.0 + probe.width(v, 20.0, true) + t.as_ref().map_or(0.0, |t| 6.0 + probe.width(&t.0, 20.0, true)) + gap; }
        let mut cv = make(w + 26.0, 38.0);
        let mut x = if left { pad } else { 26.0 + pad };
        if live { x = cv.text(&format!("{:.0}", l.fps), x, 29.0, 30.0, true, k.accent) + 5.0; x = cv.text("FPS", x, 27.0, 12.0, false, k.dim) + gap; }
        for (n, v, t) in items {
            x = cv.text(n, x, 26.0, 12.0, false, k.dim) + 6.0;
            x = cv.text(&v, x, 26.0, 20.0, true, k.text);
            if let Some((t, col)) = t { x = cv.text(&t, x + 6.0, 26.0, 20.0, true, col); }
            x += gap;
        }
        return cv.px;
    }

    let (w, x0) = (292.0, if left { 16.0 } else { 34.0 });
    let x1 = x0 + 242.0;
    let vram = h.vram_used.zip(h.vram_total).filter(|_| c.shows("VRAM"));
    let mut foot: Vec<(&str, String)> = vec![];
    if c.shows("Delay") && let Some(v) = l.latency { foot.push(("Delay", format!("{v:.0} ms"))); }
    if c.shows("Ping") && let Some(v) = l.net.ping { foot.push(("Ping", format!("{v:.0} ms"))); }
    if live && c.shows("Limit") && matches!(l.bottleneck.as_str(), "CPU" | "GPU") { foot.push(("Limit", l.bottleneck.clone())); }
    let graph = c.shows("Frame graph");
    let head = if live { if graph { 104.0 } else { 64.0 } } else if !l.helper { 30.0 } else { 8.0 };
    let rows = ["CPU", "GPU", "RAM"].iter().filter(|n| c.shows(n)).count() + vram.is_some() as usize;
    let tall = head + rows as f32 * 25.0 + if foot.is_empty() { 6.0 } else { 30.0 } + if l.alert.is_some() { 26.0 } else { 0.0 };
    let mut cv = make(w, tall);
    if live {
        let x = cv.text(&format!("{:.0}", l.fps), x0 - 1.0, 52.0, 58.0, true, k.accent);
        cv.text("FPS", x + 5.0, 52.0, 14.0, false, k.dim);
        if c.shows("1% low") && l.low1 > 0.0 { let n = format!("{:.0}", l.low1); let r = x1 - cv.width("1% low", 12.5, false) - 6.0; cv.right(&n, r, 30.0, 21.0, true, k.text); cv.right("1% low", x1, 30.0, 12.5, false, k.dim); }
        let r = x1 - cv.width("ms", 12.5, false) - 6.0;
        cv.right(&format!("{:.1}", 1000.0 / l.fps), r, 52.0, 21.0, true, k.text);
        cv.right("ms", x1, 52.0, 12.5, false, k.dim);
        if graph { cv.trace(&l.frame_graph, x0, 62.0, x1 - x0, 30.0, k.accent); }
    } else if !l.helper { cv.text("Finish setup in Vanta to see FPS", x0, 24.0, 13.0, false, k.accent); }
    let mut y = head + 16.0;
    let gb = |u: f32, m: f32| format!("{u:.1} / {m:.0} GB");
    for (n, v, t, f, col) in [("CPU", Some(format!("{:.0}%", h.cpu)), deg(h.cpu_temp), h.cpu / 100.0, cc), ("GPU", h.gpu.map(|g| format!("{g:.0}%")), deg(h.gpu_temp), h.gpu.unwrap_or(0.0) / 100.0, gc),
        ("RAM", Some(gb(h.ram_used, h.ram_total)), None, h.ram_used / h.ram_total.max(0.1), k.text), ("VRAM", vram.map(|(u, m)| gb(u, m)), None, vram.map_or(0.0, |(u, m)| u / m.max(0.1)), k.text)] {
        if !c.shows(n) || n == "VRAM" && v.is_none() { continue; }
        cv.text(n, x0, y, 13.0, false, k.dim);
        cv.ticks(x0 + 42.0, y, 105.0, f, if col == HOT { HOT } else { k.accent });
        let mut r = x1;
        if let Some(t) = t { cv.right(&t, r, y, 20.0, true, col); }
        // Loads line up even when only one temperature is known.
        if matches!(n, "CPU" | "GPU") && (h.cpu_temp.is_some() || h.gpu_temp.is_some()) { r -= 40.0; }
        if let Some(v) = v { cv.right(&v, r, y, if n.ends_with("AM") { 16.0 } else { 20.0 }, true, k.text); }
        y += 25.0;
    }
    if !foot.is_empty() {
        let mut x = x0;
        for (n, v) in foot { x = cv.text(n, x, y + 3.0, 12.5, false, k.dim) + 5.0; x = cv.text(&v, x, y + 3.0, 16.0, true, k.text) + 15.0; }
        y += 26.0;
    }
    if let Some(a) = &l.alert { cv.text(a, x0, y + 1.0, 17.0, true, HOT); }
    cv.px
}

/// One line over the game, such as "Replay saved".
pub fn draw_note(c: &Config, text: &str, good: bool, font: &Font, bold: &Font) -> Pixmap {
    let (k, s) = (look(c), c.overlay_scale);
    let text: String = if text.chars().count() > 90 { text.chars().take(88).chain("...".chars()).collect() } else { text.into() };
    let w = Canvas { s, px: Pixmap::new(1, 1).unwrap(), font, bold }.width(&text, 22.0, true) + 46.0;
    let mut cv = Canvas { s, px: Pixmap::new((w * s).ceil() as u32, (46.0 * s).ceil() as u32).unwrap(), font, bold };
    let col = if good { k.accent } else { HOT };
    let (pw, ph) = (cv.px.width() as f32, cv.px.height() as f32);
    if let Some(p) = rounded(pw, ph, 10.0 * s) { cv.px.fill_path(&p, &paint([k.bg[0], k.bg[1], k.bg[2], 225]), FillRule::Winding, Transform::identity(), None); }
    if let Some(p) = PathBuilder::from_circle(20.0 * s, 23.0 * s, 5.0 * s) { cv.px.fill_path(&p, &paint([col[0], col[1], col[2], 255]), FillRule::Winding, Transform::identity(), None); }
    cv.text(&text, 34.0, 30.5, 22.0, true, k.text);
    cv.px
}

const SET: Rgb = [92, 224, 150];
/// The tuning card: what changes, and the key for the next step.
pub fn draw_card(c: &Config, d: &Card, font: &Font, bold: &Font) -> Pixmap {
    let (k, s) = (look(c), c.overlay_scale);
    let probe = Canvas { s, px: Pixmap::new(1, 1).unwrap(), font, bold };
    let widest = |i: usize, size: f32, b: bool| d.rows.iter().map(|r| probe.width(&r[i], size, b)).fold(0.0, f32::max);
    let (a, b) = (widest(0, 17.0, false), widest(1, 17.0, false));
    let (x0, xb) = (20.0, 20.0 + a + 22.0);
    let xc = xb + if b > 0.0 { b + 22.0 } else { 0.0 };
    let keys = d.keys.iter().map(|x| probe.width(&x.0, 18.0, true) + 34.0 + probe.width(&x.1, 17.0, false)).fold(0.0, f32::max);
    let w = [xc + widest(2, 19.0, true) + 20.0, x0 * 2.0 + keys, x0 * 2.0 + probe.width(&d.title, 27.0, true), 330.0].into_iter().fold(0.0, f32::max).min(620.0);
    let mut lines = vec![String::new()];
    for word in d.note.split_whitespace() {
        let last = lines.last_mut().unwrap();
        let next = if last.is_empty() { word.to_string() } else { format!("{last} {word}") };
        if probe.width(&next, 16.0, false) > w - 2.0 * x0 && !last.is_empty() { lines.push(word.into()); } else { *last = next; }
    }
    lines.retain(|l| !l.is_empty());
    let part = |n: usize, each: f32| if n == 0 { 0.0 } else { n as f32 * each + 12.0 };
    let h = 48.0 + part(d.rows.len(), 26.0) + part(lines.len(), 21.0) + part(d.keys.len(), 30.0) + 6.0;
    let mut cv = Canvas { s, px: Pixmap::new((w * s).ceil() as u32, (h * s).ceil() as u32).unwrap(), font, bold };
    let (pw, ph) = (cv.px.width() as f32, cv.px.height() as f32);
    if let Some(p) = rounded(pw, ph, 12.0 * s) { cv.px.fill_path(&p, &paint([k.bg[0], k.bg[1], k.bg[2], 235]), FillRule::Winding, Transform::identity(), None); }
    cv.text(&d.title, x0, 35.0, 27.0, true, k.accent);
    let mut y = 48.0;
    for (i, r) in d.rows.iter().enumerate() {
        let set = d.done.get(i) == Some(&true);
        if set {
            let mut p = PathBuilder::new();
            p.move_to(5.0 * s, (y + 13.0) * s);
            p.line_to(9.0 * s, (y + 17.5) * s);
            p.line_to(16.0 * s, (y + 8.0) * s);
            if let Some(p) = p.finish() { cv.px.stroke_path(&p, &paint([SET[0], SET[1], SET[2], 255]), &Stroke { width: 2.4 * s, line_join: LineJoin::Round, ..Default::default() }, Transform::identity(), None); }
        }
        cv.text(&r[0], x0, y + 19.0, 17.0, false, k.dim);
        cv.text(&r[1], xb, y + 19.0, 17.0, false, k.dim);
        cv.text(&r[2], xc, y + 19.0, 19.0, true, if set { SET } else { k.text });
        y += 26.0;
    }
    if !d.rows.is_empty() { y += 12.0; }
    for l in &lines { cv.text(l, x0, y + 15.0, 16.0, false, k.text); y += 21.0; }
    if !lines.is_empty() { y += 12.0; }
    for (key, what) in &d.keys {
        let kw = cv.width(key, 18.0, true) + 16.0;
        cv.bar(x0, y, kw, 25.0, [k.accent[0], k.accent[1], k.accent[2], 255]);
        cv.text(key, x0 + 8.0, y + 19.0, 18.0, true, [8, 9, 14]);
        cv.text(what, x0 + kw + 10.0, y + 18.5, 17.0, false, k.text);
        y += 30.0;
    }
    cv.px
}
/// The same card as plain lines, for games that only RTSS can draw over.
fn card_text(d: &Card) -> String {
    let rows = d.rows.iter().enumerate().map(|(i, r)| format!("{}: {}{}", r[0], r[2], if d.done.get(i) == Some(&true) { " (set)" } else { "" }));
    [d.title.clone()].into_iter().chain(rows).chain((!d.note.is_empty()).then(|| d.note.clone())).chain(d.keys.iter().map(|k| format!("[{}] {}", k.0, k.1))).collect::<Vec<_>>().join("\n")
}

pub fn fonts() -> Option<(Font, Font)> {
    let f = |b: &[u8]| Font::try_from_vec(b.to_vec()).ok();
    Some((f(include_bytes!("../assets/Barlow-Medium.ttf"))?, f(include_bytes!("../assets/BarlowCondensed-SemiBold.ttf"))?))
}

/// Only true exclusive fullscreen hides ordinary windows.
fn exclusive_fullscreen() -> bool {
    use windows_sys::Win32::UI::Shell::*;
    let mut q = 0;
    unsafe { SHQueryUserNotificationState(&mut q) >= 0 && q == QUNS_RUNNING_D3D_FULL_SCREEN }
}

/// Puts a picture in a click-through window. `hidden` keeps it out of recordings.
fn show(hwnd: HWND, px: &Pixmap, hidden: bool, place: impl Fn(RECT, i32, i32) -> POINT) {
    let (w, h) = (px.width() as i32, px.height() as i32);
    unsafe {
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY), &mut mi);
        let pos = place(mi.rcMonitor, w, h);
        let screen = GetDC(null_mut());
        let dc = CreateCompatibleDC(screen);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if !bmp.is_null() {
            let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
            for (d, s) in dst.chunks_exact_mut(4).zip(px.data().chunks_exact(4)) { d.copy_from_slice(&[s[2], s[1], s[0], s[3]]); }
            let old = SelectObject(dc, bmp);
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            SetWindowDisplayAffinity(hwnd, if hidden { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE });
            UpdateLayeredWindow(hwnd, screen, &pos, &SIZE { cx: w, cy: h }, dc, &POINT { x: 0, y: 0 }, 0, &blend, ULW_ALPHA);
            SelectObject(dc, old);
            DeleteObject(bmp);
        }
        DeleteDC(dc);
        ReleaseDC(null_mut(), screen);
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

impl Overlay {
    /// Must be created on the thread that runs the message loop.
    pub fn new() -> Option<Self> {
        let (font, bold) = fonts()?;
        unsafe {
            let class = wide("VantaOverlay");
            let inst = GetModuleHandleW(std::ptr::null());
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(DefWindowProcW);
            wc.hInstance = inst;
            wc.lpszClassName = class.as_ptr();
            RegisterClassW(&wc);
            let make = || CreateWindowExW(WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.as_ptr(), class.as_ptr(), WS_POPUP, 0, 0, 1, 1, null_mut(), null_mut(), inst, null_mut());
            let (hwnd, note, tune) = (make(), make(), make());
            (!hwnd.is_null()).then_some(Self { hwnd, note, noted: false, tune, card: None, font, bold, slot: None, shown: false })
        }
    }

    /// Something of it is on the screen, so it still has to be updated or taken away.
    pub fn busy(&self) -> bool { self.shown || self.noted || self.card.is_some() || self.slot.is_some() }

    pub fn update(&mut self, c: &Config, l: &Live, visible: bool, note: Option<(String, bool)>, card: Option<Card>) {
        let rtss = (visible || note.is_some() || card.is_some()) && !l.anti_cheat && match c.overlay_engine { OverlayEngine::Window => false, OverlayEngine::Rtss => true, OverlayEngine::Auto => exclusive_fullscreen() } && frames::rtss_open(false).is_some();
        if rtss {
            let line = note.as_ref().map(|n| format!("<C={}>{}<C>", if n.1 { "FFFFFF" } else { "FF4D5A" }, n.0));
            self.rtss(Some(&[line, visible.then(|| osd_text(c, l)), card.as_ref().map(card_text)].into_iter().flatten().collect::<Vec<_>>().join("\n")));
        } else if self.slot.is_some() { self.rtss(None); }
        if visible && !rtss { self.window(c, l); } else if self.shown { unsafe { ShowWindow(self.hwnd, SW_HIDE) }; self.shown = false; }
        let card = card.filter(|_| !rtss && !self.tune.is_null());
        if card != self.card {
            match &card {
                Some(k) => show(self.tune, &draw_card(c, k, &self.font, &self.bold), true, |r, w, h| POINT { x: r.right - w - 24, y: r.top + ((r.bottom - r.top - h) / 2).max(16) }),
                None => { unsafe { ShowWindow(self.tune, SW_HIDE) }; }
            }
            self.card = card;
        }
        match note.filter(|_| !rtss && !self.note.is_null()) {
            Some((t, good)) => { let px = draw_note(c, &t, good, &self.font, &self.bold); show(self.note, &px, true, |r, w, _| POINT { x: (r.left + r.right - w) / 2, y: r.top + 56 }); self.noted = true; }
            None => if self.noted { unsafe { ShowWindow(self.note, SW_HIDE) }; self.noted = false; }
        }
    }

    fn window(&mut self, c: &Config, l: &Live) {
        let px = draw(c, l, &self.font, &self.bold);
        show(self.hwnd, &px, !c.overlay_in_clips, |r, w, h| {
            let (left, top) = match c.overlay_corner { Corner::TopLeft => (true, true), Corner::TopRight => (false, true), Corner::BottomLeft => (true, false), Corner::BottomRight => (false, false) };
            POINT { x: if left { r.left + 16 } else { r.right - w - 16 }, y: if top { r.top + 16 } else { r.bottom - h - 16 } }
        });
        self.shown = true;
    }

    /// Writes our text into a free RTSS slot, or releases the slot on `None`.
    fn rtss(&mut self, text: Option<&str>) {
        const OWNER: &str = "Vanta";
        let Some(m) = frames::rtss_open(true) else { self.slot = None; return };
        let (size, off, n) = (m.u32(20) as usize, m.u32(24) as usize, m.u32(28).min(64) as usize);
        let owner = |i: usize| m.text(off + i * size + 256, 256);
        // Slot 0 belongs to Afterburner by convention.
        let slot = (1..n).find(|&i| owner(i) == OWNER).or_else(|| text.and((1..n).find(|&i| owner(i).is_empty())));
        let Some(i) = slot else { return };
        let locks = m.u32(4) >= 0x2000e;
        if locks && !m.try_lock(36) { return; }
        let e = off + i * size;
        m.put_text(e + 256, 256, if text.is_some() { OWNER } else { "" });
        m.put_text(e, 256, "");
        if m.u32(4) >= 0x20007 { m.put_text(e + 512, 4096, text.unwrap_or("")); } else { m.put_text(e, 256, text.unwrap_or("")); }
        m.put_u32(32, m.u32(32).wrapping_add(1));
        if locks { m.unlock(36); }
        self.slot = text.map(|_| i);
    }
}
impl Drop for Overlay { fn drop(&mut self) { if self.slot.is_some() { self.rtss(None); } unsafe { DestroyWindow(self.hwnd); DestroyWindow(self.note); DestroyWindow(self.tune); } } }

/// RTSS text is not UTF-8, so stay with plain ASCII.
fn osd_text(c: &Config, l: &Live) -> String {
    let hex = |r: Rgb| format!("{:02X}{:02X}{:02X}", r[0], r[1], r[2]);
    let k = look(c);
    let (a, t, d) = (hex(k.accent), hex(k.text), hex(k.dim));
    let fps = if l.fps > 0.0 { format!("{:.0}", l.fps) } else { "--".into() };
    let (ct, gt) = (num(l.hw.cpu_temp, "C"), num(l.hw.gpu_temp, "C"));
    let (cc, gc) = (hex(heat(l.hw.cpu_temp, c.cpu_alert, k.text)), hex(heat(l.hw.gpu_temp, c.gpu_alert, k.text)));
    let on = |n: &str, s: String| if c.shows(n) { s } else { String::new() };
    let small = || on("CPU", format!("  CPU <C={cc}>{:.0}% {ct}<C={d}>", l.hw.cpu)) + &on("GPU", format!("  GPU <C={gc}>{} {gt}<C={d}>", num(l.hw.gpu, "%")));
    let mut s = match c.overlay_style {
        OverlayStyle::Minimal => format!("<C={a}>{fps}<C={d}> FPS{}<C>", small()),
        OverlayStyle::Compact => format!("<C={a}>{fps}<C={d}> FPS{}{}{}<C>", on("1% low", format!("  1% <C={t}>{:.0}<C={d}>", l.low1)), small(), on("Ping", format!("  PING <C={t}>{}<C={d}>", num(l.net.ping, "")))),
        OverlayStyle::Full => {
            let mut s = format!("<C={a}>{fps} FPS<C={d}>{}  {}", on("1% low", format!("  1% low <C={t}>{:.0}<C={d}>", l.low1)), if l.fps > 0.0 { format!("{:.1} ms", 1000.0 / l.fps) } else { "-- ms".into() });
            for (n, v) in [("CPU", format!("<C={cc}>{:.0}%  {ct}", l.hw.cpu)), ("GPU", format!("<C={gc}>{}  {gt}", num(l.hw.gpu, "%"))), ("RAM", format!("<C={t}>{:.1} / {:.0} GB", l.hw.ram_used, l.hw.ram_total)),
                ("VRAM", format!("<C={t}>{} GB", l.hw.vram_used.map_or("--".into(), |v| format!("{v:.1}")))), ("Ping", format!("<C={t}>{}", num(l.net.ping, " ms"))), ("Delay", format!("<C={t}>{}", num(l.latency, " ms"))), ("Limit", format!("<C={t}>{}", l.bottleneck))] {
                s += &on(n, format!("\n{:<6}{v}<C={d}>", n.to_uppercase()));
            }
            s + "<C>"
        }
    };
    if let Some(x) = &l.alert { s += &format!("\n<C=FF4D5A>{}<C>", x.replace('°', "")); }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Set VANTA_SHOTS to a folder to look at every style.
    #[test]
    fn draws_every_style() {
        let (f, b) = fonts().unwrap();
        let mut l = Live { fps: 141.0, low1: 98.0, latency: Some(24.0), bottleneck: "GPU".into(), alert: Some("GPU is hot: 85°C".into()), frame_graph: (0..160).map(|i| 7.0 + if i % 37 == 0 { 14.0 } else { (i % 5) as f32 }).collect(), ..Default::default() };
        l.hw = crate::sensors::Hw { cpu: 46.0, cpu_temp: Some(68.0), gpu: Some(98.0), gpu_temp: Some(85.0), ram_used: 11.2, ram_total: 15.8, vram_used: Some(7.4), vram_total: Some(12.0), ..Default::default() };
        l.net.ping = Some(23.0);
        for (n, t, good) in [("a", "Replay saved: last 30 seconds", true), ("b", "Replay not saved. Replay runs while gaming mode is on. Turn gaming mode on first.", false)] {
            let p = draw_note(&Config::default(), t, good, &f, &b);
            assert!(p.width() > 200);
            if let Ok(d) = std::env::var("VANTA_SHOTS") { p.save_png(format!("{d}/note_{n}.png")).unwrap(); }
        }
        use crate::{tune::{Change, Shot}, tuner::{BACK, HIDE, LEARN, RESTART, Stage, Tuning, card}};
        let ch = |a: &str, b: &str, c: &str| Change { name: a.into(), from: b.into(), to: c.into(), ..Default::default() };
        let s = |fps| Some(Shot { fps, ..Default::default() });
        let t = Tuning { stage: Stage::Plan, auto: true, read: vec![("Lighting".into(), "Cinematic".into()), ("Shadows".into(), "Medium".into())], saved: 1_790_000_000, done: vec![true, false, false], expect: 71.0, before: s(57.0), changes: vec![ch("Video > Upscale Mode", "NVIDIA DLSS 4.5", "NVIDIA DLSS 4.0"), ch("Graphics > Lighting Quality", "Cinematic", "High"), ch("Graphics > Shadow Quality", "Medium", "Low")], ..Default::default() };
        for (n, t) in [("plan", t.clone()), ("worse", Tuning { stage: Stage::Done, worse: true, after: s(50.0), note: "Slower than before. Put the old settings back, or measure again if this was a heavier place than before.".into(), ..t.clone() }), ("again", Tuning { stage: Stage::Again, note: "3 set.".into(), ..t })] {
            let d = card(&t, &Config::default(), &[HIDE, RESTART, BACK]).unwrap();
            assert_eq!(d.keys.len(), if n == "again" { 2 } else { 3 });
            // One key never stands for both directions.
            assert_eq!((d.more.iter().any(|k| k.0 == RESTART), d.more.iter().any(|k| k.0 == BACK)), (n == "plan", n == "worse"));
            let p = draw_card(&Config::default(), &d, &f, &b);
            assert!(p.width() > 300 && p.height() > 100);
            if let Ok(d) = std::env::var("VANTA_SHOTS") { p.save_png(format!("{d}/card_{n}.png")).unwrap(); }
        }
        let learn = Tuning { stage: Stage::Learn, trial: crate::learn::Trial { place: "Graphics > Volumetric Fog Quality".into(), from: "Ultra".into(), to: "Medium".into(), n: 2, of: 6, seen: false }, note: "Shadows is free here.".into(), ..Default::default() };
        let d = card(&learn, &Config::default(), &[HIDE, LEARN]).unwrap();
        assert!(d.rows.len() == 1 && d.keys.len() == 3 && d.note.contains("press Apply"));
        if let Ok(p) = std::env::var("VANTA_SHOTS") { draw_card(&Config::default(), &d, &f, &b).save_png(format!("{p}/card_learn.png")).unwrap(); }
        for theme in [ThemeKind::Minimal, ThemeKind::Neon, ThemeKind::Glass] {
            for style in [OverlayStyle::Minimal, OverlayStyle::Compact, OverlayStyle::Full] {
                let p = draw(&Config { theme, overlay_style: style, overlay_scale: 1.0, ..Default::default() }, &l, &f, &b);
                assert!(p.pixels().iter().filter(|p| p.alpha() == 255).count() > 100);
                if style == OverlayStyle::Full && theme == ThemeKind::Minimal && let Ok(d) = std::env::var("VANTA_SHOTS") {
                    // What people see before setup, without a game's frame data.
                    let plain = Live { hw: crate::sensors::Hw { cpu_temp: None, ..l.hw.clone() }, net: l.net.clone(), ..Default::default() };
                    draw(&Config { theme, overlay_scale: 1.0, ..Default::default() }, &plain, &f, &b).save_png(format!("{d}/o_plain.png")).unwrap();
                }
                if let Ok(d) = std::env::var("VANTA_SHOTS") { p.save_png(format!("{d}/o_{theme:?}_{style:?}.png")).unwrap(); }
            }
        }
    }
}
