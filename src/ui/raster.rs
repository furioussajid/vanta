//! Draws the window's shapes on the processor. No graphics driver is involved, so nothing here can
//! flicker with a game, and a game keeps the whole graphics card for itself.
use egui::{Color32, ImageData, Rect, Shape, TextureId, TexturesDelta, TextureFilter, TextureWrapMode, epaint::{ClippedPrimitive, ClippedShape, Mesh, Primitive, Vertex}};
use std::collections::HashMap;

struct Level { w: usize, h: usize, px: Vec<Color32> }
/// Level 0 is the picture itself. The others are halved copies for pictures drawn small.
struct Tex { levels: Vec<Level>, smooth: bool, repeat: bool, mips: bool }

impl Tex {
    fn halve(&mut self) {
        self.levels.truncate(1);
        while self.mips {
            let l = self.levels.last().unwrap();
            if l.w < 4 || l.h < 4 { break; }
            let (w, h) = (l.w / 2, l.h / 2);
            let mut px = Vec::with_capacity(w * h);
            for y in 0..h { for x in 0..w {
                let p = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(a, b)| l.px[(y * 2 + b) * l.w + x * 2 + a].to_array());
                let m = |k: usize| ((p[0][k] as u32 + p[1][k] as u32 + p[2][k] as u32 + p[3][k] as u32 + 2) / 4) as u8;
                px.push(Color32::from_rgba_premultiplied(m(0), m(1), m(2), m(3)));
            } }
            self.levels.push(Level { w, h, px });
        }
    }
    /// Colour at a normalized position, 0 to 255 per channel.
    #[inline(always)]
    fn at(&self, l: &Level, mut u: f32, mut v: f32) -> [f32; 4] {
        if self.repeat { u -= u.floor(); v -= v.floor(); }
        let (x, y) = (u * l.w as f32, v * l.h as f32);
        let (mx, my) = (l.w as i32 - 1, l.h as i32 - 1);
        let get = |x: i32, y: i32| l.px[y.clamp(0, my) as usize * l.w + x.clamp(0, mx) as usize].to_array();
        if !self.smooth { return get(x.floor() as i32, y.floor() as i32).map(f32::from); }
        let (x, y) = (x - 0.5, y - 0.5);
        let (fx, fy) = (x.floor(), y.floor());
        let (ix, iy, tx, ty) = (fx as i32, fy as i32, x - fx, y - fy);
        let a = get(ix, iy);
        // Letters and unscaled pictures sit exactly on the picture's own pixels.
        if tx < 0.004 && ty < 0.004 { return a.map(f32::from); }
        let (b, c, d) = (get(ix + 1, iy), get(ix, iy + 1), get(ix + 1, iy + 1));
        std::array::from_fn(|k| {
            let top = a[k] as f32 + (b[k] as f32 - a[k] as f32) * tx;
            let low = c[k] as f32 + (d[k] as f32 - c[k] as f32) * tx;
            top + (low - top) * ty
        })
    }
}

/// A block of the window in pixels: left, top, right, bottom.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Area { pub l: i32, pub t: i32, pub r: i32, pub b: i32 }
impl Area {
    fn cut(self, o: Area) -> Area { Area { l: self.l.max(o.l), t: self.t.max(o.t), r: self.r.min(o.r), b: self.b.min(o.b) } }
    pub fn empty(self) -> bool { self.l >= self.r || self.t >= self.b }
}

#[derive(Default)]
pub struct Painter { tex: HashMap<TextureId, Tex> }

impl Painter {
    /// Returns the pictures already on screen that look different now.
    pub fn update(&mut self, d: &TexturesDelta) -> Vec<TextureId> {
        let mut redraw = vec![];
        for (id, parts) in &d.set { for p in parts {
            let ImageData::Color(img) = &p.image;
            match (p.pos, self.tex.get_mut(id)) {
                (Some([x, y]), Some(t)) => {
                    let l = &mut t.levels[0];
                    for (row, src) in img.pixels().chunks_exact(img.resolution()[0]).enumerate() { let at = (y + row) * l.w + x; l.px[at..at + src.len()].copy_from_slice(src); }
                    t.halve();
                }
                _ => {
                    if self.tex.contains_key(id) { redraw.push(*id); }
                    let o = p.options;
                    let mut t = Tex { levels: vec![Level { w: img.resolution()[0], h: img.resolution()[1], px: img.pixels().to_vec() }], smooth: o.magnification == TextureFilter::Linear, repeat: o.wrap_mode != TextureWrapMode::ClampToEdge, mips: o.mipmap_mode.is_some() };
                    t.halve();
                    self.tex.insert(*id, t);
                }
            }
        } }
        redraw
    }
    pub fn free(&mut self, d: &TexturesDelta) { for id in &d.free { self.tex.remove(id); } }

    /// Draws everything that touches `dirty`. Pixels are 0x00RRGGBB, rows from the top.
    pub fn paint(&self, out: &mut [u32], w: usize, scale: f32, list: &[ClippedPrimitive], dirty: Area) {
        if dirty.empty() { return; }
        let rows = &mut out[dirty.t as usize * w..dirty.b as usize * w];
        let high = (dirty.b - dirty.t) as usize;
        let area = high * (dirty.r - dirty.l) as usize;
        // Measured: waking many threads for a few milliseconds of work is slower than one thread and costs far more.
        let n = if area < 500_000 { 1 } else if area < 2_500_000 { 2 } else { 3 };
        let each = high.div_ceil(n);
        std::thread::scope(|s| for (i, band) in rows.chunks_mut(each * w).enumerate() {
            let t = dirty.t + (i * each) as i32;
            let part = Area { t, b: t + (band.len() / w) as i32, ..dirty };
            let mut work = move || self.band(band, w, scale, list, part);
            if n == 1 { work() } else { s.spawn(work); }
        });
    }
    fn band(&self, out: &mut [u32], w: usize, scale: f32, list: &[ClippedPrimitive], part: Area) {
        for y in 0..(part.b - part.t) as usize { out[y * w + part.l as usize..y * w + part.r as usize].fill(0); }
        for p in list {
            let clip = pixels(p.clip_rect, scale).cut(part);
            if clip.empty() { continue; }
            if let Primitive::Mesh(m) = &p.primitive && let Some(t) = self.tex.get(&m.texture_id) { mesh(out, w, scale, m, t, clip, part.t); }
        }
    }
}

fn pixels(r: Rect, s: f32) -> Area { Area { l: (r.min.x * s).round() as i32, t: (r.min.y * s).round() as i32, r: (r.max.x * s).round() as i32, b: (r.max.y * s).round() as i32 } }

/// Triangle corners in 1/256 pixel. Whole numbers leave no gaps and no double pixels between neighbours.
fn fix(v: f32) -> i64 { (v.clamp(-30_000.0, 30_000.0) * 256.0).round() as i64 }

fn mesh(out: &mut [u32], w: usize, scale: f32, m: &Mesh, tex: &Tex, clip: Area, top: i32) {
    for t in m.indices.chunks_exact(3) {
        let mut v: [&Vertex; 3] = [&m.vertices[t[0] as usize], &m.vertices[t[1] as usize], &m.vertices[t[2] as usize]];
        let at = |v: &Vertex| (fix(v.pos.x * scale), fix(v.pos.y * scale));
        let mut p = v.map(at);
        let area = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[1].1 - p[0].1) * (p[2].0 - p[0].0);
        if area == 0 { continue; }
        if area < 0 { v.swap(1, 2); p.swap(1, 2); }
        let area = area.unsigned_abs() as f64;
        let (y0, y1) = (p.iter().map(|p| p.1).min().unwrap(), p.iter().map(|p| p.1).max().unwrap());
        let (y0, y1) = ((((y0 - 128) >> 8) as i32).max(clip.t), ((((y1 + 128) >> 8) + 1) as i32).min(clip.b));
        if y0 >= y1 { continue; }
        // Each edge as a*x + b*y + c >= 0 for points inside. Pixels exactly on an edge belong to one side only.
        let e: [(i64, i64, i64); 3] = std::array::from_fn(|i| {
            let (s, t) = (p[(i + 1) % 3], p[(i + 2) % 3]);
            let (a, b) = (s.1 - t.1, t.0 - s.0);
            let own = a > 0 || a == 0 && b > 0;
            (a, b, -(a * s.0 + b * s.1) - if own { 0 } else { 1 })
        });
        let col = v.map(|v| v.color.to_array().map(f32::from));
        let flat = v[0].color == v[1].color && v[1].color == v[2].color;
        let plain = v[0].uv == v[1].uv && v[1].uv == v[2].uv;
        // Change per pixel to the right and down.
        let slope = |q: [f32; 3]| { let (d1, d2) = ((q[1] - q[0]) as f64, (q[2] - q[0]) as f64); (((d1 * (p[2].1 - p[0].1) as f64 - d2 * (p[1].1 - p[0].1) as f64) / area * 256.0) as f32, ((d2 * (p[1].0 - p[0].0) as f64 - d1 * (p[2].0 - p[0].0) as f64) / area * 256.0) as f32) };
        let (us, vs) = (slope(v.map(|v| v.uv.x)), slope(v.map(|v| v.uv.y)));
        let cs: [(f32, f32); 4] = std::array::from_fn(|k| if flat { (0.0, 0.0) } else { slope([col[0][k], col[1][k], col[2][k]]) });
        // The halved copy closest to the size on screen.
        let mut lod = 0;
        if tex.levels.len() > 1 && !plain {
            let (tw, th) = (tex.levels[0].w as f32, tex.levels[0].h as f32);
            let step = (us.0 * tw).hypot(vs.0 * th).max((us.1 * tw).hypot(vs.1 * th));
            lod = ((step.max(1.0).log2() + 0.1) as usize).min(tex.levels.len() - 1);
        }
        let level = &tex.levels[lod];
        // Rounded corners are cut into thin triangles, so the slope is rarely exactly zero.
        let upright = (vs.0 * level.h as f32 * (clip.r - clip.l) as f32).abs() < 0.1;
        let one = plain.then(|| tex.at(level, v[0].uv.x, v[0].uv.y));
        for y in y0..y1 {
            let cy = ((y as i64) << 8) + 128;
            // Which pixels of this row are inside all three edges.
            let (mut l, mut r) = (clip.l as i64, clip.r as i64);
            for (a, b, c) in e {
                let k = b * cy + c + a * 128;
                let a = a * 256;
                match a.cmp(&0) {
                    std::cmp::Ordering::Greater => l = l.max((-k).div_euclid(a) + if (-k).rem_euclid(a) != 0 { 1 } else { 0 }),
                    std::cmp::Ordering::Less => r = r.min(k.div_euclid(-a) + 1),
                    std::cmp::Ordering::Equal => if k < 0 { r = l; },
                }
            }
            if l >= r { continue; }
            let row = (y - top) as usize * w;
            let line = &mut out[row + l as usize..row + r as usize];
            let (dx, dy) = (l as f32 + 0.5 - p[0].0 as f32 / 256.0, y as f32 + 0.5 - p[0].1 as f32 / 256.0);
            let mut c: [f32; 4] = std::array::from_fn(|k| col[0][k] + cs[k].0 * dx + cs[k].1 * dy);
            let (u, tv) = (v[0].uv.x + us.0 * dx + us.1 * dy, v[0].uv.y + vs.0 * dx + vs.1 * dy);
            match (one, flat) {
                // One colour.
                (Some(t), true) => {
                    let s: [u32; 4] = std::array::from_fn(|k| (c[k] * t[k] / 255.0 + 0.5) as u32);
                    if s[3] >= 255 { line.fill(s[0] << 16 | s[1] << 8 | s[2]); } else if s != [0; 4] { for d in line { *d = over(s, *d); } }
                }
                // A colour that changes: a little noise hides the steps in soft light.
                (Some(t), false) => {
                    // Whole numbers with 16 bits after the point.
                    let part = |k: usize, v: f32| (v * t[k] / 255.0 * 65536.0) as i32;
                    let mut at: [i32; 4] = std::array::from_fn(|k| part(k, c[k]));
                    let by: [i32; 4] = std::array::from_fn(|k| part(k, cs[k].0));
                    let noise = &NOISE[y as usize % 64];
                    for (i, d) in line.iter_mut().enumerate() {
                        let n = noise[(l as usize + i) % 64];
                        let s: [u32; 4] = std::array::from_fn(|k| ((at[k] + if k < 3 { n } else { 32768 }) >> 16).clamp(0, 255) as u32);
                        *d = over(s, *d);
                        for k in 0..4 { at[k] += by[k]; }
                    }
                }
                // An upright picture in its own colours, such as a cover.
                _ if flat && col[0] == [255.0; 4] && tex.smooth && !tex.repeat && upright => {
                    let (mx, my) = (level.w as i32 - 1, level.h as i32 - 1);
                    let v = ((tv * level.h as f32 - 0.5) * 256.0).round() as i32;
                    let pick = |y: i32| { let y = y.clamp(0, my) as usize * level.w; &level.px[y..y + level.w] };
                    let (up, low, fy) = (pick(v >> 8), pick((v >> 8) + 1), (v & 255) as u32);
                    let mut x = ((u as f64 * level.w as f64 - 0.5) * 65536.0).round() as i64 + 128;
                    let by = (us.0 as f64 * level.w as f64 * 65536.0).round() as i64;
                    for d in line {
                        let (ix, fx) = ((x >> 16) as i32, (x >> 8 & 255) as u32);
                        x += by;
                        let (a, b) = (ix.clamp(0, mx) as usize, (ix + 1).clamp(0, mx) as usize);
                        let read = |p: Color32| u32::from_be_bytes(p.to_array());
                        let s = if fx | fy == 0 { read(up[a]) } else { blend(blend(read(up[a]), read(up[b]), fx), blend(read(low[a]), read(low[b]), fx), fy) };
                        if s & 255 == 255 { *d = s >> 8; } else if s != 0 { *d = over([s >> 24, s >> 16 & 255, s >> 8 & 255, s & 255], *d); }
                    }
                }
                _ => for (i, d) in line.iter_mut().enumerate() {
                    let t = tex.at(level, u + us.0 * i as f32, tv + vs.0 * i as f32);
                    if t[3] > 0.0 || t[0] > 0.0 || t[1] > 0.0 || t[2] > 0.0 {
                        let s: [u32; 4] = std::array::from_fn(|k| (c[k] * t[k] / 255.0 + 0.5).clamp(0.0, 255.0) as u32);
                        *d = if s[3] >= 255 { s[0] << 16 | s[1] << 8 | s[2] } else { over(s, *d) };
                    }
                    if !flat { for k in 0..4 { c[k] += cs[k].0; } }
                },
            }
        }
    }
}

/// Mixes two colours, two channels at a time. `f` is 0 to 255.
#[inline(always)]
fn blend(a: u32, b: u32, f: u32) -> u32 {
    let half = |a: u32, b: u32| ((a * (256 - f) + b * f + 0x0080_0080) >> 8) & 0x00FF_00FF;
    half(a & 0x00FF_00FF, b & 0x00FF_00FF) | half(a >> 8 & 0x00FF_00FF, b >> 8 & 0x00FF_00FF) << 8
}

/// Puts a colour, already multiplied by its opacity, over what is there.
#[inline(always)]
fn over(s: [u32; 4], d: u32) -> u32 {
    let keep = 255 - s[3].min(255);
    // Red and blue travel together in one number.
    let mix = |s: u32, d: u32| {
        let x = d * keep + 0x0080_0080;
        let x = ((x + (x >> 8 & 0x00FF_00FF)) >> 8 & 0x00FF_00FF) + s;
        let full = x & 0x0100_0100;
        (x | (full - (full >> 8))) & 0x00FF_00FF
    };
    mix(s[0] << 16 | s[2], d & 0x00FF_00FF) | mix(s[1], d >> 8 & 255) << 8
}

/// Fixed noise for soft light, 0 to 1 with 16 bits after the point.
static NOISE: std::sync::LazyLock<[[i32; 64]; 64]> = std::sync::LazyLock::new(|| std::array::from_fn(|y| std::array::from_fn(|x| {
    let n = 52.982_918 * (0.067_110_56 * (x as f32 + 0.5) + 0.005_837_15 * (y as f32 + 0.5)).fract();
    (((n.fract() - 0.5) * 0.95 + 0.5) * 65536.0) as i32
})));

/// Whether a shape is drawn with one of these pictures.
fn shows(s: &Shape, pics: &[TextureId]) -> bool {
    match s { Shape::Rect(r) => r.brush.as_ref().is_some_and(|b| pics.contains(&b.fill_texture_id)), Shape::Mesh(m) => pics.contains(&m.texture_id), Shape::Vec(v) => v.iter().any(|s| shows(s, pics)), _ => false }
}

/// The part of the window that differs between two frames, or nothing.
pub fn changed(old: &[ClippedShape], new: &[ClippedShape], pics: &[TextureId], scale: f32, w: i32, h: i32) -> Option<Area> {
    let renewed: Vec<&ClippedShape> = if pics.is_empty() { vec![] } else { new.iter().filter(|s| shows(&s.shape, pics)).collect() };
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[head..], &new[head..]);
    let tail = old.iter().rev().zip(new.iter().rev()).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[..old.len() - tail], &new[..new.len() - tail]);
    let mut r = Rect::NOTHING;
    let mut add = |s: &ClippedShape| { let b = (s.transform_after_tessellation * s.shape.visual_bounding_rect()).intersect(s.clip_rect); if b.is_positive() || b.width() >= 0.0 && b.height() >= 0.0 { r |= b; } };
    if old.len() == new.len() { for (a, b) in old.iter().zip(new).filter(|(a, b)| a != b) { add(a); add(b); } } else { old.iter().chain(new).for_each(&mut add); }
    renewed.into_iter().for_each(&mut add);
    if r.min.x > r.max.x || r.min.y > r.max.y { return None; }
    // Room for soft edges.
    let a = Area { l: (r.min.x * scale).floor() as i32 - 2, t: (r.min.y * scale).floor() as i32 - 2, r: (r.max.x * scale).ceil() as i32 + 2, b: (r.max.y * scale).ceil() as i32 + 2 }.cut(Area { l: 0, t: 0, r: w, b: h });
    (!a.empty()).then_some(a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, pos2, vec2};
    fn white() -> Painter { let mut p = Painter::default(); p.tex.insert(TextureId::default(), Tex { levels: vec![Level { w: 1, h: 1, px: vec![Color32::WHITE] }], smooth: true, repeat: false, mips: false }); p }
    fn draw(m: Mesh, w: usize, h: usize) -> Vec<u32> {
        let mut out = vec![0; w * h];
        let a = Area { l: 0, t: 0, r: w as i32, b: h as i32 };
        white().paint(&mut out, w, 1.0, &[ClippedPrimitive { clip_rect: Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32)), primitive: Primitive::Mesh(m) }], a);
        out
    }
    /// Half-transparent fans show at once if neighbours leave a gap or cover a pixel twice.
    #[test]
    fn triangles_meet_without_gaps_or_overlap() {
        let mut m = Mesh::default();
        let c = Color32::from_rgba_premultiplied(100, 100, 100, 100);
        m.colored_vertex(pos2(20.3, 19.7), c);
        for i in 0..=16 { let a = i as f32 / 16.0 * std::f32::consts::TAU; m.colored_vertex(pos2(20.0 + 70.0 * a.cos(), 20.0 + 70.0 * a.sin()), c); if i > 0 { m.add_triangle(0, i, i + 1); } }
        assert!(draw(m, 40, 40).iter().all(|p| *p == 100 << 16 | 100 << 8 | 100));
    }
    #[test]
    fn rectangles_are_exact() {
        let mut m = Mesh::default();
        m.add_colored_rect(Rect::from_min_max(pos2(3.0, 2.0), pos2(7.0, 5.0)), Color32::from_rgb(1, 2, 3));
        let o = draw(m, 10, 8);
        for y in 0..8 { for x in 0..10 { assert_eq!(o[y * 10 + x], if (3..7).contains(&x) && (2..5).contains(&y) { 0x010203 } else { 0 }, "{x} {y}"); } }
    }
    #[test]
    fn colours_mix_exactly() {
        for a in (0..=255).step_by(5) { for d in 0..=255u32 { for s in [0, a / 2, a] {
            let x = d * (255 - a) + 128;
            let want = (s + ((x + (x >> 8)) >> 8)).min(255);
            assert_eq!(over([s, s, s, a], d << 16 | d << 8 | d), want << 16 | want << 8 | want);
        } } }
        assert_eq!(over([255, 200, 255, 0], 0x0010_FF10), 0x00FF_FFFF);
        for f in 0..256 { assert_eq!(blend(0xFF80_0011, 0xFF80_0011, f), 0xFF80_0011); }
        assert_eq!(blend(0, 0xFFFF_FFFF, 128), 0x8080_8080);
    }
    #[test]
    fn only_the_changed_part_is_found() {
        let s = |x: f32| ClippedShape::new(Rect::EVERYTHING, Shape::rect_filled(Rect::from_min_size(pos2(x, 10.0), vec2(10.0, 10.0)), 0.0, Color32::RED));
        assert_eq!(changed(&[s(0.0), s(50.0)], &[s(0.0), s(50.0)], &[], 1.0, 200, 200), None);
        let a = changed(&[s(0.0), s(50.0), s(90.0)], &[s(0.0), s(60.0), s(90.0)], &[], 1.0, 200, 200).unwrap();
        assert!(a.l <= 50 && a.l >= 45 && a.r >= 70 && a.r <= 75);
    }
}
