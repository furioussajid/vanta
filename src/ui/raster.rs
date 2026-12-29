//! Draws the window's shapes on the processor. No graphics driver is involved, so nothing here can
//! flicker with a game, and a game keeps the whole graphics card for itself.
use egui::{Color32, ImageData, Rect, Shape, TextureId, TexturesDelta, TextureFilter, TextureWrapMode, epaint::{ClippedPrimitive, ClippedShape, Mesh, Primitive, Vertex}};
use std::{arch::x86_64::*, collections::HashMap};

struct Level { w: usize, h: usize, px: Vec<Color32>, /// Without any transparency.
    solid: bool }
/// Level 0 is the picture itself. The others are halved copies for pictures drawn small.
struct Tex { levels: Vec<Level>, smooth: bool, repeat: bool, mips: bool }

impl Tex {
    /// The halved copy closest to the size on screen. `us` and `vs` are the steps in the picture per pixel right and down.
    fn level(&self, plain: bool, us: (f32, f32), vs: (f32, f32)) -> &Level {
        if self.levels.len() < 2 || plain { return &self.levels[0]; }
        let (tw, th) = (self.levels[0].w as f32, self.levels[0].h as f32);
        let step = (us.0 * tw).hypot(vs.0 * th).max((us.1 * tw).hypot(vs.1 * th));
        &self.levels[((step.max(1.0).log2() + 0.1) as usize).min(self.levels.len() - 1)]
    }
    fn halve(&mut self) {
        self.levels.truncate(1);
        self.levels[0].solid = self.levels[0].px.iter().all(|p| p.a() == 255);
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
            self.levels.push(Level { w, h, solid: l.solid, px });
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
                    let mut t = Tex { levels: vec![Level { w: img.resolution()[0], h: img.resolution()[1], px: img.pixels().to_vec(), solid: false }], smooth: o.magnification == TextureFilter::Linear, repeat: o.wrap_mode != TextureWrapMode::ClampToEdge, mips: o.mipmap_mode.is_some() };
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
        let n = if area < 600_000 { 1 } else if area < 2_500_000 { 2 } else { 3 };
        let each = high.div_ceil(n);
        std::thread::scope(|s| for (i, band) in rows.chunks_mut(each * w).enumerate().collect::<Vec<_>>().into_iter().rev() {
            let t = dirty.t + (i * each) as i32;
            let part = Area { t, b: t + (band.len() / w) as i32, ..dirty };
            let mut work = move || self.band(band, w, scale, list, part);
            // This thread draws the first part itself, once the others are on their way.
            if i == 0 { work() } else { s.spawn(work); }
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
    let mut at = 0;
    while at + 3 <= m.indices.len() {
        // Letters, pictures and plain boxes are two triangles that make up an upright rectangle.
        if at + 6 <= m.indices.len() && quad(out, w, scale, m, &m.indices[at..at + 6], tex, clip, top) { at += 6; continue; }
        triangle(out, w, scale, m, &m.indices[at..at + 3], tex, clip, top);
        at += 3;
    }
}

/// Draws an upright rectangle of one colour in one go. False: these two triangles are something else.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn quad(out: &mut [u32], w: usize, scale: f32, m: &Mesh, i: &[u32], tex: &Tex, clip: Area, top: i32) -> bool {
    if i[3] != i[2] || i[4] != i[1] { return false; }
    let [a, b, c, d] = [i[0], i[1], i[2], i[5]].map(|i| &m.vertices[i as usize]);
    if a.pos.y != b.pos.y || c.pos.y != d.pos.y || a.pos.x != c.pos.x || b.pos.x != d.pos.x || a.uv.y != b.uv.y || c.uv.y != d.uv.y || a.uv.x != c.uv.x || b.uv.x != d.uv.x { return false; }
    if a.color != b.color || a.color != c.color || a.color != d.color || a.pos.x > b.pos.x || a.pos.y > c.pos.y { return false; }
    let (x0, y0, x1, y1) = (fix(a.pos.x * scale), fix(a.pos.y * scale), fix(b.pos.x * scale), fix(c.pos.y * scale));
    // The first pixel whose middle is inside. A middle right on the edge belongs to the left and upper side.
    let first = |v: i64| ((v + 127) >> 8) as i32;
    let r = Area { l: first(x0), t: first(y0), r: first(x1), b: first(y1) }.cut(clip);
    if r.empty() || x1 == x0 || y1 == y0 { return true; }
    let (us, vs) = ((b.uv.x - a.uv.x) * 256.0 / (x1 - x0) as f32, (c.uv.y - a.uv.y) * 256.0 / (y1 - y0) as f32);
    let col = a.color.to_array().map(f32::from);
    let plain = a.uv == b.uv && a.uv == c.uv;
    let level = tex.level(plain, (us, 0.0), (0.0, vs));
    let ink = Ink { tex, level, one: plain.then(|| tex.at(level, a.uv.x, a.uv.y)), flat: true, cs: [0.0; 4], du: us, dv: 0.0 };
    let dx = r.l as f32 + 0.5 - x0 as f32 / 256.0;
    for y in r.t..r.b {
        let row = (y - top) as usize * w;
        let dy = y as f32 + 0.5 - y0 as f32 / 256.0;
        ink.row(&mut out[row + r.l as usize..row + r.r as usize], r.l as usize, y as usize, col, a.uv.x + us * dx, a.uv.y + vs * dy);
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn triangle(out: &mut [u32], w: usize, scale: f32, m: &Mesh, t: &[u32], tex: &Tex, clip: Area, top: i32) {
    let mut v: [&Vertex; 3] = [&m.vertices[t[0] as usize], &m.vertices[t[1] as usize], &m.vertices[t[2] as usize]];
    let at = |v: &Vertex| (fix(v.pos.x * scale), fix(v.pos.y * scale));
    let mut p = v.map(at);
    let (y0, y1) = (p.iter().map(|p| p.1).min().unwrap(), p.iter().map(|p| p.1).max().unwrap());
    let (y0, y1) = ((((y0 - 128) >> 8) as i32).max(clip.t), ((((y1 + 128) >> 8) + 1) as i32).min(clip.b));
    if y0 >= y1 { return; }
    let area = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[1].1 - p[0].1) * (p[2].0 - p[0].0);
    if area == 0 { return; }
    if area < 0 { v.swap(1, 2); p.swap(1, 2); }
    let area = area.unsigned_abs() as f64;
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
    let (us, vs) = if plain { Default::default() } else { (slope(v.map(|v| v.uv.x)), slope(v.map(|v| v.uv.y))) };
    let cs: [(f32, f32); 4] = std::array::from_fn(|k| if flat { (0.0, 0.0) } else { slope([col[0][k], col[1][k], col[2][k]]) });
    let level = tex.level(plain, us, vs);
    let ink = Ink { tex, level, one: plain.then(|| tex.at(level, v[0].uv.x, v[0].uv.y)), flat, cs: cs.map(|c| c.0), du: us.0, dv: vs.0 };
    for y in y0..y1 {
        let cy = ((y as i64) << 8) + 128;
        // Which pixels of this row are inside all three edges.
        let (mut l, mut r) = (clip.l as i64, clip.r as i64);
        for (a, b, c) in e {
            let k = b * cy + c + a * 128;
            let a = a * 256;
            match a.cmp(&0) {
                std::cmp::Ordering::Greater => l = l.max(-(k.div_euclid(a))),
                std::cmp::Ordering::Less => r = r.min(k.div_euclid(-a) + 1),
                std::cmp::Ordering::Equal => if k < 0 { r = l; },
            }
        }
        if l >= r { continue; }
        let row = (y - top) as usize * w;
        let (dx, dy) = (l as f32 + 0.5 - p[0].0 as f32 / 256.0, y as f32 + 0.5 - p[0].1 as f32 / 256.0);
        let c: [f32; 4] = std::array::from_fn(|k| col[0][k] + cs[k].0 * dx + cs[k].1 * dy);
        ink.row(&mut out[row + l as usize..row + r as usize], l as usize, y as usize, c, v[0].uv.x + us.0 * dx + us.1 * dy, v[0].uv.y + vs.0 * dx + vs.1 * dy);
    }
}

/// What a shape is filled with, and how that changes from one pixel to the next.
struct Ink<'a> { tex: &'a Tex, level: &'a Level, /// The same point of the picture everywhere.
    one: Option<[f32; 4]>, flat: bool, cs: [f32; 4], du: f32, dv: f32 }
impl Ink<'_> {
    /// Fills a part of a row. `c` is the colour and `u`, `v` the place in the picture at its first pixel.
    #[inline(always)]
    fn row(&self, line: &mut [u32], l: usize, y: usize, mut c: [f32; 4], u: f32, v: f32) {
        match (self.one, self.flat) {
            // One colour.
            (Some(t), true) => {
                let s: [u32; 4] = std::array::from_fn(|k| (c[k] * t[k] / 255.0 + 0.5) as u32);
                if s[3] >= 255 { line.fill(s[0] << 16 | s[1] << 8 | s[2]); } else if s != [0; 4] { wash(line, s); }
            }
            // A colour that changes: a little noise hides the steps in soft light. Whole numbers with 16 bits after the point.
            (Some(t), false) => {
                let part = |k: usize, v: f32| (v * t[k] / 255.0 * 65536.0) as i32;
                shade(line, std::array::from_fn(|k| part(k, c[k])), std::array::from_fn(|k| part(k, self.cs[k])), &NOISE[y % 64], l);
            }
            // An upright picture, such as a cover or a letter. Rounded corners are cut into thin triangles, so the slope is
            // rarely exactly zero there, but over the few pixels of such a row it does not matter.
            _ if self.tex.smooth && !self.tex.repeat && (self.dv * self.level.h as f32 * line.len() as f32).abs() < 0.2 => picture(line, self.level, u, v, self.du, c, self.cs, self.flat),
            _ => for (i, d) in line.iter_mut().enumerate() {
                let t = self.tex.at(self.level, u + self.du * i as f32, v + self.dv * i as f32);
                if t[3] > 0.0 || t[0] > 0.0 || t[1] > 0.0 || t[2] > 0.0 {
                    let s: [u32; 4] = std::array::from_fn(|k| (c[k] * t[k] / 255.0 + 0.5).clamp(0.0, 255.0) as u32);
                    *d = if s[3] >= 255 { s[0] << 16 | s[1] << 8 | s[2] } else { over(s, *d) };
                }
                if !self.flat { for (c, s) in c.iter_mut().zip(self.cs) { *c += s; } }
            },
        }
    }
}

// Several pixels at a time. SSE2 is part of every 64-bit processor, so nothing has to be asked first.

/// Two pixels, already multiplied by their opacity, over two others. Eight numbers of 16 bits: blue, green, red, opacity.
#[inline(always)]
fn over2(s: __m128i, d: __m128i) -> __m128i {
    unsafe {
        let a = _mm_shufflehi_epi16::<0xFF>(_mm_shufflelo_epi16::<0xFF>(s));
        let x = _mm_add_epi16(_mm_mullo_epi16(d, _mm_sub_epi16(_mm_set1_epi16(255), a)), _mm_set1_epi16(128));
        _mm_add_epi16(_mm_srli_epi16::<8>(_mm_add_epi16(x, _mm_srli_epi16::<8>(x))), s)
    }
}
/// One half-transparent colour over a row.
fn wash(line: &mut [u32], s: [u32; 4]) {
    unsafe {
        let (zero, keep) = (_mm_setzero_si128(), _mm_set1_epi32(0x00FF_FFFF));
        let c = _mm_unpacklo_epi8(_mm_set1_epi32((s[3] << 24 | s[0] << 16 | s[1] << 8 | s[2]) as i32), zero);
        let mut four = line.chunks_exact_mut(4);
        for d in &mut four {
            let p = d.as_mut_ptr() as *mut __m128i;
            let v = _mm_loadu_si128(p);
            _mm_storeu_si128(p, _mm_and_si128(_mm_packus_epi16(over2(c, _mm_unpacklo_epi8(v, zero)), over2(c, _mm_unpackhi_epi8(v, zero))), keep));
        }
        for d in four.into_remainder() { *d = over(s, *d); }
    }
}
/// A colour that changes along the row, with noise.
fn shade(line: &mut [u32], at: [i32; 4], by: [i32; 4], noise: &[i32; 64], l: usize) {
    unsafe {
        let order = |v: [i32; 4]| _mm_set_epi32(v[3], v[0], v[1], v[2]);
        let (zero, full) = (_mm_setzero_si128(), _mm_set1_epi16(255));
        let (colours, half) = (_mm_set_epi32(0, -1, -1, -1), _mm_set_epi32(32768, 0, 0, 0));
        let (mut a, by) = (order(at), order(by));
        for (i, d) in line.chunks_mut(2).enumerate() {
            let next = |a: __m128i, x: usize| _mm_srai_epi32::<16>(_mm_add_epi32(a, _mm_or_si128(_mm_and_si128(_mm_set1_epi32(noise[x % 64]), colours), half)));
            let b = _mm_add_epi32(a, by);
            let s = _mm_packs_epi32(next(a, l + i * 2), next(b, l + i * 2 + 1));
            let s = _mm_min_epi16(_mm_max_epi16(s, zero), full);
            a = _mm_add_epi32(b, by);
            put(d, s);
        }
    }
}
/// Lays two finished pixels over one or two of the row.
#[inline(always)]
fn put(d: &mut [u32], s: __m128i) {
    unsafe {
        let zero = _mm_setzero_si128();
        let two = d.len() == 2;
        let old = if two { _mm_loadl_epi64(d.as_ptr() as *const __m128i) } else { _mm_cvtsi32_si128(d[0] as i32) };
        let r = _mm_packus_epi16(over2(s, _mm_unpacklo_epi8(old, zero)), zero);
        d[0] = _mm_cvtsi128_si32(r) as u32 & 0x00FF_FFFF;
        if two { d[1] = _mm_cvtsi128_si32(_mm_srli_si128::<4>(r)) as u32 & 0x00FF_FFFF; }
    }
}
/// The widest part of a picture that is mixed ahead for one row.
const WIDE: usize = 2052;
/// An upright picture, smoothly scaled and tinted.
#[allow(clippy::too_many_arguments)]
fn picture(line: &mut [u32], level: &Level, u: f32, v: f32, du: f32, c: [f32; 4], cs: [f32; 4], flat: bool) {
    let (mx, my) = (level.w as i32 - 1, level.h as i32 - 1);
    let v = ((v * level.h as f32 - 0.5) * 256.0).round() as i32;
    let pick = |y: i32| { let y = y.clamp(0, my) as usize * level.w; &level.px[y..y + level.w] };
    let (up, low, fy) = (pick(v >> 8), pick((v >> 8) + 1), (v & 255) as i16);
    let mut x = ((u as f64 * level.w as f64 - 0.5) * 65536.0).round() as i64 + 128;
    let by = (du as f64 * level.w as f64 * 65536.0).round() as i64;
    let own = flat && c == [255.0; 4];
    unsafe {
        let (zero, half, full) = (_mm_setzero_si128(), _mm_set1_epi16(128), _mm_set1_epi16(255));
        let (wu, wl) = (_mm_set1_epi16(256 - fy), _mm_set1_epi16(fy));
        // The tint, 0 to 255 with 16 bits after the point.
        let order = |v: [f32; 4]| { let v = v.map(|v| (v * 65536.0) as i32); _mm_set_epi32(v[3], v[2], v[1], v[0]) };
        let (mut tint, step) = (order(c), order(cs));
        // Two neighbours in one row of the picture.
        let pair = |row: &[Color32], a: usize, b: usize| {
            let p = if b == a + 1 { _mm_loadl_epi64(row.get_unchecked(a..b + 1).as_ptr() as *const __m128i) } else { _mm_set_epi32(0, 0, i32::from_le_bytes(row[b].to_array()), i32::from_le_bytes(row[a].to_array())) };
            _mm_unpacklo_epi8(p, zero)
        };
        if own && level.solid && by >= 0 && line.len() >= 16 {
            // Two passes for the wide rows of covers: the two rows of the picture become one, four pixels at a time, then across.
            let (first, last) = ((x >> 16).clamp(0, mx as i64) as usize, (((x + by * line.len() as i64) >> 16) + 1).clamp(0, mx as i64) as usize);
            if last - first < WIDE - 4 {
                let mut one = [std::mem::MaybeUninit::<u32>::uninit(); WIDE];
                let mixed = one.as_mut_ptr() as *mut u32;
                let (up, low) = (&up[first..=last], &low[first..=last]);
                let n = up.len();
                let blend = |a: __m128i, b: __m128i| {
                    let f = |a, b| _mm_srli_epi16::<8>(_mm_add_epi16(_mm_add_epi16(_mm_mullo_epi16(a, wu), _mm_mullo_epi16(b, wl)), half));
                    _mm_packus_epi16(f(_mm_unpacklo_epi8(a, zero), _mm_unpacklo_epi8(b, zero)), f(_mm_unpackhi_epi8(a, zero), _mm_unpackhi_epi8(b, zero)))
                };
                let mut i = 0;
                while i + 4 <= n { _mm_storeu_si128(mixed.add(i) as *mut __m128i, blend(_mm_loadu_si128(up.as_ptr().add(i) as *const __m128i), _mm_loadu_si128(low.as_ptr().add(i) as *const __m128i))); i += 4; }
                while i < n { *mixed.add(i) = _mm_cvtsi128_si32(blend(_mm_cvtsi32_si128(i32::from_le_bytes(up[i].to_array())), _mm_cvtsi32_si128(i32::from_le_bytes(low[i].to_array())))) as u32; i += 1; }
                // The last pixel once more, so that the one at the edge has a neighbour.
                *mixed.add(n) = *mixed.add(n - 1);
                for d in line {
                    let at = x - ((first as i64) << 16);
                    x += by;
                    let (i, fx) = if at < 0 { (0, 0) } else { (((at >> 16) as usize).min(n - 1), (at >> 8 & 255) as i16) };
                    let p = _mm_unpacklo_epi8(_mm_loadl_epi64(mixed.add(i) as *const __m128i), zero);
                    let m = _mm_mullo_epi16(p, _mm_unpacklo_epi64(_mm_set1_epi16(256 - fx), _mm_set1_epi16(fx)));
                    let s = _mm_shufflelo_epi16::<0xC6>(_mm_srli_epi16::<8>(_mm_add_epi16(_mm_add_epi16(m, _mm_srli_si128::<8>(m)), half)));
                    *d = _mm_cvtsi128_si32(_mm_packus_epi16(s, zero)) as u32 & 0x00FF_FFFF;
                }
                return;
            }
        }
        for d in line {
            let (ix, fx) = ((x >> 16) as i32, (x >> 8 & 255) as i16);
            x += by;
            let (a, b) = (ix.clamp(0, mx) as usize, (ix + 1).clamp(0, mx) as usize);
            let top = pair(up, a, b);
            // Down first, then across.
            let p = if fy == 0 { top } else { _mm_srli_epi16::<8>(_mm_add_epi16(_mm_add_epi16(_mm_mullo_epi16(top, wu), _mm_mullo_epi16(pair(low, a, b), wl)), half)) };
            let mut s = if fx == 0 { p } else {
                let m = _mm_mullo_epi16(p, _mm_unpacklo_epi64(_mm_set1_epi16(256 - fx), _mm_set1_epi16(fx)));
                _mm_srli_epi16::<8>(_mm_add_epi16(_mm_add_epi16(m, _mm_srli_si128::<8>(m)), half))
            };
            if !own {
                // Colour times tint divided by 255, rounded like everywhere else.
                let t = _mm_min_epi16(_mm_max_epi16(_mm_packs_epi32(_mm_srai_epi32::<16>(_mm_add_epi32(tint, _mm_set1_epi32(32768))), zero), zero), full);
                if !flat { tint = _mm_add_epi32(tint, step); }
                let m = _mm_add_epi16(_mm_mullo_epi16(s, t), half);
                s = _mm_srli_epi16::<8>(_mm_add_epi16(m, _mm_srli_epi16::<8>(m)));
            }
            // From red first to blue first.
            let s = _mm_shufflelo_epi16::<0xC6>(s);
            if own && level.solid { *d = _mm_cvtsi128_si32(_mm_packus_epi16(s, zero)) as u32 & 0x00FF_FFFF; continue; }
            let k = _mm_cvtsi128_si32(_mm_packus_epi16(s, zero)) as u32;
            if k >= 0xFF00_0000 { *d = k & 0x00FF_FFFF; } else if k != 0 { *d = _mm_cvtsi128_si32(_mm_packus_epi16(over2(s, _mm_unpacklo_epi8(_mm_cvtsi32_si128(*d as i32), zero)), zero)) as u32 & 0x00FF_FFFF; }
        }
    }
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

fn bounds(s: &ClippedShape) -> Rect { (s.transform_after_tessellation * s.shape.visual_bounding_rect()).intersect(s.clip_rect) }
/// The shapes that reach into this part of the window. The rest need not be turned into triangles.
pub fn within(all: Vec<ClippedShape>, a: Area, scale: f32) -> Vec<ClippedShape> {
    let r = Rect::from_min_max(egui::pos2(a.l as f32, a.t as f32) / scale, egui::pos2(a.r as f32, a.b as f32) / scale).expand(2.0 / scale);
    all.into_iter().filter(|s| bounds(s).intersects(r)).collect()
}

/// The part of the window that differs between two frames, or nothing.
pub fn changed(old: &[ClippedShape], new: &[ClippedShape], pics: &[TextureId], scale: f32, w: i32, h: i32) -> Option<Area> {
    let renewed: Vec<&ClippedShape> = if pics.is_empty() { vec![] } else { new.iter().filter(|s| shows(&s.shape, pics)).collect() };
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[head..], &new[head..]);
    let tail = old.iter().rev().zip(new.iter().rev()).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[..old.len() - tail], &new[..new.len() - tail]);
    let mut r = Rect::NOTHING;
    let mut add = |s: &ClippedShape| { let b = bounds(s); if b.is_positive() || b.width() >= 0.0 && b.height() >= 0.0 { r |= b; } };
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
    fn white() -> Painter { let mut p = Painter::default(); p.tex.insert(TextureId::default(), Tex { levels: vec![Level { w: 1, h: 1, px: vec![Color32::WHITE], solid: true }], smooth: true, repeat: false, mips: false }); p }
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
    }
    /// Several pixels at once give the same as one at a time.
    #[test]
    fn fast_rows_match_the_slow_way() {
        let mut n = 7u32;
        let mut rnd = move || { n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); n >> 8 };
        for _ in 0..300 {
            let old: Vec<u32> = (0..1 + rnd() as usize % 23).map(|_| rnd() & 0x00FF_FFFF).collect();
            let a = rnd() % 256;
            let s = [rnd() % (a + 1), rnd() % (a + 1), rnd() % (a + 1), a];
            let mut got = old.clone();
            wash(&mut got, s);
            assert_eq!(got, old.iter().map(|d| over(s, *d)).collect::<Vec<_>>());
            // A colour that changes.
            let (at, by) = (s.map(|v| (v << 16) as i32), [(); 4].map(|_| rnd() as i32 % 400_000 - 200_000));
            let (l, noise) = (rnd() as usize % 90, &NOISE[rnd() as usize % 64]);
            let mut got = old.clone();
            shade(&mut got, at, by, noise, l);
            let want: Vec<u32> = old.iter().enumerate().map(|(i, d)| over(std::array::from_fn(|k| ((at[k] + by[k] * i as i32 + if k < 3 { noise[(l + i) % 64] } else { 32768 }) >> 16).clamp(0, 255) as u32), *d)).collect();
            assert_eq!(got, want);
        }
        // A scaled and tinted picture may differ by a rounding step.
        let px: Vec<Color32> = (0..12 * 9).map(|_| { let a = rnd() % 256; let mut c = || (rnd() % (a + 1)) as u8; Color32::from_rgba_premultiplied(c(), c(), c(), a as u8) }).collect();
        let t = Tex { levels: vec![Level { w: 12, h: 9, px, solid: false }], smooth: true, repeat: false, mips: false };
        for _ in 0..300 {
            let old: Vec<u32> = (0..1 + rnd() as usize % 40).map(|_| rnd() & 0x00FF_FFFF).collect();
            let mut part = || (rnd() % 1000) as f32 / 1000.0;
            let (u, v, du, c, cs) = (part(), part(), part() / 30.0, [part() * 255.0; 4], [part() / 2.0 - 0.25; 4]);
            let mut got = old.clone();
            picture(&mut got, &t.levels[0], u, v, du, c, cs, false);
            for (i, (g, o)) in got.iter().zip(&old).enumerate() {
                let x = t.at(&t.levels[0], u + du * i as f32, v);
                let want = over(std::array::from_fn(|k| ((c[k] + cs[k] * i as f32).clamp(0.0, 255.0) * x[k] / 255.0 + 0.5) as u32), *o);
                for k in [0, 8, 16] { assert!((g >> k & 255).abs_diff(want >> k & 255) <= 3, "{g:06x} {want:06x} at {i}"); }
            }
        }
        // A cover: solid, in its own colours, also a little past its edges.
        let px: Vec<Color32> = (0..30 * 9).map(|_| Color32::from_rgb(rnd() as u8, rnd() as u8, rnd() as u8)).collect();
        let t = Tex { levels: vec![Level { w: 30, h: 9, px, solid: true }], smooth: true, repeat: false, mips: false };
        for _ in 0..300 {
            let mut part = || (rnd() % 1000) as f32 / 1000.0;
            let (u, v, du) = (part() * 0.6 - 0.05, part(), part() / 30.0);
            let mut got = vec![0; 16 + rnd() as usize % 30];
            picture(&mut got, &t.levels[0], u, v, du, [255.0; 4], [0.0; 4], true);
            for (i, g) in got.iter().enumerate() {
                let x = t.at(&t.levels[0], u + du * i as f32, v);
                for (k, c) in [(16, 0), (8, 1), (0, 2)] { assert!(((g >> k & 255) as f32 - x[c]).abs() <= 3.0, "{g:06x} {x:?} at {i}"); }
            }
        }
    }
    /// The short way for rectangles covers the same pixels as two triangles.
    #[test]
    fn boxes_match_two_triangles() {
        let p = white();
        let clip = Area { l: 1, t: 1, r: 38, b: 39 };
        for i in 0..200 {
            let f = |k: i32| ((i * k) % 97) as f32 * 0.137;
            let mut m = Mesh::default();
            m.add_colored_rect(Rect::from_min_max(pos2(f(7), f(5)), pos2(14.5 + f(11), 13.0 + f(3))), Color32::from_rgba_premultiplied(90, 60, 30, 120));
            let (mut a, mut b) = (vec![0u32; 1600], vec![0u32; 1600]);
            let t = &p.tex[&TextureId::default()];
            assert!(quad(&mut a, 40, 1.0, &m, &m.indices, t, clip, 0));
            for k in m.indices.chunks_exact(3) { triangle(&mut b, 40, 1.0, &m, k, t, clip, 0); }
            assert!(a == b, "{i}");
        }
    }
    #[test]
    fn only_the_changed_part_is_found() {
        let s = |x: f32| ClippedShape::new(Rect::EVERYTHING, Shape::rect_filled(Rect::from_min_size(pos2(x, 10.0), vec2(10.0, 10.0)), 0.0, Color32::RED));
        assert_eq!(changed(&[s(0.0), s(50.0)], &[s(0.0), s(50.0)], &[], 1.0, 200, 200), None);
        let a = changed(&[s(0.0), s(50.0), s(90.0)], &[s(0.0), s(60.0), s(90.0)], &[], 1.0, 200, 200).unwrap();
        assert!(a.l <= 50 && a.l >= 45 && a.r >= 70 && a.r <= 75);
    }
}
