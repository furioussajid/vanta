//! Sets a game's own menu the way a player would: reads the screen, presses a key, reads again.
//! Reading is done by the text recognition that is part of Windows. No AI, nothing leaves the PC.
use crate::win;
use std::{ptr::null_mut, thread, time::Duration};

/// A piece of text on the screen. Places are shares of the picture, so they fit every resolution.
#[derive(Clone, Debug, PartialEq)]
pub struct Text { pub s: String, pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
impl Text {
    fn right(&self) -> f32 { self.x + self.w }
    fn middle(&self) -> f32 { self.y + self.h / 2.0 }
}
pub struct Picture { pub w: u32, pub h: u32, pub bgra: Vec<u8> }

/// One menu setting and the value it should get. `values` and `file` run in step: what the menu
/// shows, with other spellings after a bar, and what the settings file calls it.
#[derive(Clone, Debug, PartialEq)]
pub struct Goal { pub id: String, pub name: String, pub tab: &'static str, pub label: &'static str, pub values: Vec<String>, pub file: Vec<String>, pub to: usize, /// A lower value that is already set stays.
    pub only_down: bool }
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome { Set(Option<usize>), Already(usize), Failed(String) }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key { Left, Right, Apply, Menu, Select }

/// What the steps below need from a game. The tests put a drawn menu in its place.
pub trait Game {
    fn look(&mut self, larger: bool) -> Result<Vec<Text>, String>;
    fn key(&mut self, k: Key);
    fn point(&mut self, x: f32, y: f32);
    fn click(&mut self);
    fn wheel(&mut self, down: bool);
    /// Height of the picture as a share of its width.
    fn shape(&self) -> f32;
    /// Shows a line on the card over the game.
    fn say(&mut self, _: &str) {}
    fn rest(&self, ms: u64) { thread::sleep(Duration::from_millis(ms)); }
}

// ---- comparing what was read ----------------------------------------------
/// Letters that are often mistaken for each other become one.
fn fold(s: &str) -> Vec<char> { s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).map(|c| match c { 'l' | 'i' => '1', 'o' => '0', c => c }).collect() }
fn distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut old = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() { let next = (old + (x != y) as usize).min(row[j] + 1).min(row[j + 1] + 1); old = row[j + 1]; row[j + 1] = next; }
    }
    row[b.len()]
}
/// How far a text is from what was expected, or none when it is something else.
fn close(read: &str, want: &str) -> Option<usize> {
    let r = fold(read);
    want.split('|').filter_map(|w| { let w = fold(w); let d = distance(&r, &w); (!r.is_empty() && d <= if w.len() < 4 { 0 } else { (w.len() / 5).max(1) }).then_some(d) }).min()
}
/// The value a text stands for. Two equally good answers count as none.
fn which(read: &str, values: &[String]) -> Option<usize> {
    let mut all: Vec<_> = values.iter().enumerate().filter_map(|(i, v)| close(read, v).map(|d| (d, i))).collect();
    all.sort();
    match all[..] { [] => None, [a] => Some(a.1), [a, b, ..] => (a.0 < b.0).then_some(a.1) }
}

/// The label of a row, on the left side.
fn row<'a>(t: &'a [Text], label: &str) -> Option<&'a Text> { t.iter().filter(|x| x.x < 0.4).filter_map(|x| close(&x.s, label).map(|d| (d, x))).min_by_key(|x| x.0).map(|x| x.1) }
/// The text to the right of a label, and where its middle is.
fn value(t: &[Text], r: &Text) -> Option<(String, f32)> {
    let mut v: Vec<&Text> = t.iter().filter(|x| x.x > r.right() + 0.01 && x.right() < 0.66 && (x.middle() - r.middle()).abs() < r.h.max(0.012) && x.s.chars().any(char::is_alphanumeric)).collect();
    v.sort_by(|a, b| a.x.total_cmp(&b.x));
    let (a, b) = (v.first()?, v.last()?);
    Some((v.iter().map(|x| x.s.as_str()).collect::<Vec<_>>().join(" "), (a.x + b.right()) / 2.0))
}

// ---- working the menu -----------------------------------------------------
/// The heading of a settings page. Only counts next to other headings, as the same word may stand elsewhere.
fn tab<'a>(t: &'a [Text], name: &str) -> Option<&'a Text> {
    let best = |n: &str| t.iter().filter(|x| x.y < 0.3).filter_map(|x| close(&x.s, n).map(|d| (d, x))).min_by_key(|x| x.0).map(|x| x.1);
    let x = best(name)?;
    let near = ["Video", "Graphics", "Audio", "Input", "Accessibility"].iter().filter(|n| **n != name && best(n).is_some_and(|o| (o.middle() - x.middle()).abs() < 0.03)).count();
    (near >= 2).then_some(x)
}
fn hit(g: &mut dyn Game, t: &Text) { g.point(t.x + t.w / 2.0, t.middle()); g.rest(150); g.click(); g.rest(700); }

/// The way to the settings, deepest first, so that what is already open is never opened again.
/// Nothing else is ever clicked: these menus also hold things like loading a save.
const WAY: [&str; 3] = ["Settings|Game Settings", "Options|Option", "Others|Other"];

/// Opens one page of the settings, from the game itself if it has to. If the way is not found,
/// the user is asked to open it and the work goes on from there.
fn open(g: &mut dyn Game, name: &str) -> Result<(), String> {
    let (mut tries, mut asked, mut told) = ([0; WAY.len()], false, false);
    for i in 0..150 {
        let t = g.look(i % 2 == 1)?;
        if let Some(x) = tab(&t, name) { let x = x.clone(); hit(g, &x); return Ok(()); }
        if i < 14 {
            let next = (0..WAY.len()).find_map(|k| { let x = t.iter().filter(|x| x.y < 0.88).filter_map(|x| close(&x.s, WAY[k]).map(|d| (d, x))).min_by_key(|x| x.0)?.1; Some((k, x.clone())) }.filter(|x| tries[x.0] < 2));
            if let Some((k, x)) = next {
                // A click may only mark an entry, so the second time it is also confirmed.
                hit(g, &x);
                if tries[k] == 1 { g.key(Key::Select); g.rest(700); }
                tries[k] += 1;
                continue;
            }
            // Once only: a second press would close what the first one opened.
            if !asked && i > 0 && tries == [0; WAY.len()] { asked = true; g.key(Key::Menu); g.rest(1300); } else { g.rest(300); }
            continue;
        }
        if !told { told = true; g.say(&format!("Please open the game's settings at {name}. Vanta goes on by itself.")); }
        g.rest(600);
    }
    Err(format!("The game's {name} settings were not found on the screen. The game must be in English."))
}

/// Looks for a row, scrolling through the list if it is not in view.
fn find(g: &mut dyn Game, label: &str) -> Result<Option<(Text, Vec<Text>)>, String> {
    for larger in [false, true] { let t = g.look(larger)?; if let Some(r) = row(&t, label) { return Ok(Some((r.clone(), t))); } }
    g.point(0.3, 0.5);
    for down in [false, true] {
        let mut last = vec![];
        for _ in 0..12 {
            g.wheel(down);
            g.rest(250);
            let t = g.look(false)?;
            if let Some(r) = row(&t, label) { g.rest(150); let t = g.look(false)?; return Ok(Some((row(&t, label).unwrap_or(r).clone(), t))); }
            let now: Vec<String> = t.iter().filter(|x| x.x < 0.4).map(|x| x.s.clone()).collect();
            if now == last { break; }
            last = now;
        }
    }
    Ok(None)
}

fn set(g: &mut dyn Game, goal: &Goal) -> Result<Outcome, String> {
    let (mut dir, mut arrows, mut stuck) = (1i32, false, 0);
    let mut first: Option<Option<usize>> = None;
    let mut last: Option<(Vec<char>, Option<usize>)> = None;
    for _ in 0..goal.values.len() * 3 + 10 {
        let Some((mut r, mut t)) = find(g, goal.label)? else { return Ok(Outcome::Failed("not found in the menu".into())) };
        // A second look at another size settles what could not be read.
        if value(&t, &r).and_then(|v| which(&v.0, &goal.values)).is_none() { let u = g.look(true)?; if let Some(x) = row(&u, goal.label) && value(&u, x).is_some() { r = x.clone(); t = u; } }
        // Very short words are missed now and then. The next press shows another one.
        let (text, center) = value(&t, &r).unwrap_or((String::new(), 0.467));
        let now = which(&text, &goal.values);
        let start = *first.get_or_insert(now);
        if last.is_none() && goal.only_down && let Some(i) = now && i <= goal.to { return Ok(Outcome::Already(i)); }
        if now == Some(goal.to) { return Ok(if last.is_none() { Outcome::Already(goal.to) } else { Outcome::Set(start.or((goal.values.len() == 2).then_some(1 - goal.to.min(1)))) }); }
        if let Some((old, i)) = &last {
            if if now.is_some() || i.is_some() { now == *i } else { fold(&text) == *old } {
                // At one end, or this way of pressing does nothing here.
                stuck += 1;
                match stuck { 1 | 3 => dir = -dir, 2 => arrows = true, _ => return Ok(Outcome::Failed("the game did not let Vanta change it".into())) }
            } else {
                stuck = 0;
                if let (Some(a), Some(b)) = (*i, now) && b.abs_diff(goal.to) > a.abs_diff(goal.to) { dir = -dir; }
            }
        }
        last = Some((fold(&text), now));
        g.point(r.x + r.w / 2.0, r.middle());
        g.rest(140);
        if arrows { g.point(center + dir as f32 * 0.149 * g.shape(), r.middle()); g.rest(140); g.click(); } else { g.key(if dir > 0 { Key::Right } else { Key::Left }); }
        g.rest(280);
    }
    Ok(Outcome::Failed("it did not reach the wanted value".into()))
}

/// Presses the menu's own Apply, and says yes if it asks.
fn apply(g: &mut dyn Game) -> Result<(), String> {
    let before = g.look(false)?;
    if !before.iter().any(|t| t.y > 0.8 && close(&t.s, "Apply").is_some()) { return Ok(()); }
    g.key(Key::Apply);
    g.rest(900);
    let now = g.look(false)?;
    let yes = now.iter().find(|t| (0.25..0.85).contains(&t.y) && (0.2..0.8).contains(&t.x) && close(&t.s, "Confirm|Yes|OK|Accept|Apply|Keep changes").is_some() && !before.iter().any(|b| b.s == t.s && (b.y - t.y).abs() < 0.02)).cloned();
    if let Some(y) = yes { hit(g, &y); }
    Ok(())
}

/// Works through the goals page by page. An error means it had to stop; what was done so far is in `done`.
pub fn run(g: &mut dyn Game, goals: &[Goal], done: &mut Vec<(usize, Outcome)>) -> Result<(), String> {
    let mut tabs: Vec<&str> = vec![];
    for x in goals { if !tabs.contains(&x.tab) { tabs.push(x.tab); } }
    for t in tabs {
        open(g, t)?;
        let from = done.len();
        for (i, x) in goals.iter().enumerate().filter(|x| x.1.tab == t) { let o = set(g, x)?; done.push((i, o)); }
        if !done[from..].iter().any(|d| matches!(d.1, Outcome::Set(_))) { continue; }
        apply(g)?;
        // What the game shows after that is what counts.
        for d in done[from..].iter_mut().filter(|d| matches!(d.1, Outcome::Set(_))) {
            let x = &goals[d.0];
            if let Some((r, t)) = find(g, x.label)? && let Some(v) = value(&t, &r).and_then(|v| which(&v.0, &x.values)) && v != x.to { d.1 = Outcome::Failed("the game put it back".into()); }
        }
    }
    Ok(())
}

// ---- the real screen, mouse and keys --------------------------------------
/// Reads all text in a picture with the recognition built into Windows.
pub fn read(p: &Picture) -> Result<Vec<Text>, String> {
    use windows::{Globalization::Language, Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap}, Media::Ocr::OcrEngine, Storage::Streams::DataWriter};
    let go = || -> windows::core::Result<Vec<Text>> {
        let engine = OcrEngine::TryCreateFromLanguage(&Language::CreateLanguage(&"en-US".into())?).or_else(|_| OcrEngine::TryCreateFromUserProfileLanguages())?;
        let w = DataWriter::new()?;
        w.WriteBytes(&p.bgra)?;
        let bmp = SoftwareBitmap::CreateCopyFromBuffer(&w.DetachBuffer()?, BitmapPixelFormat::Bgra8, p.w as i32, p.h as i32)?;
        let mut out = vec![];
        for line in engine.RecognizeAsync(&bmp)?.join()?.Lines()? {
            let mut part: Option<Text> = None;
            for word in line.Words()? {
                let (r, s) = (word.BoundingRect()?, word.Text()?.to_string());
                let t = Text { s, x: r.X / p.w as f32, y: r.Y / p.h as f32, w: r.Width / p.w as f32, h: r.Height / p.h as f32 };
                // Words far apart belong to different columns, even when they are on one line.
                let gap = 1.6 * t.h * p.h as f32 / p.w as f32;
                match &mut part {
                    Some(a) if t.x - a.right() < gap => { a.s = format!("{} {}", a.s, t.s); let (top, end) = (a.y.min(t.y), (a.y + a.h).max(t.y + t.h)); a.w = t.right() - a.x; (a.y, a.h) = (top, end - top); }
                    _ => out.extend(part.replace(t)),
                }
            }
            out.extend(part);
        }
        Ok(out)
    };
    go().map_err(|_| "Windows could not read the screen. Add English under Windows language settings, then try again.".to_string())
}
/// Larger letters are read better on small screens.
fn enlarge(p: &Picture) -> Picture {
    let (w, h) = (p.w * 3 / 2, p.h * 3 / 2);
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h { for x in 0..w {
        let (fx, fy) = (x * 2, y * 2);
        let (x0, y0, ax, ay) = (fx / 3, fy / 3, fx % 3, fy % 3);
        let (x1, y1) = ((x0 + 1).min(p.w - 1), (y0 + 1).min(p.h - 1));
        let at = |x: u32, y: u32, k: u32| p.bgra[((y * p.w + x) * 4 + k) as usize] as u32;
        for k in 0..4 { bgra.push((((3 - ax) * (3 - ay) * at(x0, y0, k) + ax * (3 - ay) * at(x1, y0, k) + (3 - ax) * ay * at(x0, y1, k) + ax * ay * at(x1, y1, k)) / 9) as u8); }
    } }
    Picture { w, h, bgra }
}

/// The game in front. Everything stops as soon as it is no longer there, or the user says so.
pub struct Player<F: Fn() -> bool, S: Fn(&str)> { front: F, tell: S, area: (i32, i32, i32, i32), log: String, last: Option<Picture> }
impl<F: Fn() -> bool, S: Fn(&str)> Player<F, S> {
    pub fn new(front: F, tell: S) -> Self { Self { front, tell, area: win::front_area(), log: String::new(), last: None } }
    /// Keeps what was read and pressed, for when a menu did not work out. It stays on this PC.
    pub fn save_log(&self, dir: &std::path::Path) {
        let _ = std::fs::write(dir.join("tune-menu.txt"), &self.log);
        if let Some(p) = &self.last {
            let rgb: Vec<u8> = p.bgra.chunks_exact(4).flat_map(|c| [c[2], c[1], c[0]]).collect();
            let _ = image::save_buffer(dir.join("tune-menu.png"), &rgb, p.w, p.h, image::ExtendedColorType::Rgb8);
        }
    }
    fn capture(&self) -> Option<Picture> {
        use windows_sys::Win32::Graphics::Gdi::*;
        let (x, y, w, h) = self.area;
        if w < 300 || h < 200 { return None; }
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        unsafe {
            let screen = GetDC(null_mut());
            let dc = CreateCompatibleDC(screen);
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(dc, bmp);
            let ok = BitBlt(dc, 0, 0, w, h, screen, x, y, SRCCOPY) != 0;
            SelectObject(dc, old);
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
            let n = GetDIBits(dc, bmp, 0, h as u32, bgra.as_mut_ptr() as *mut _, &mut bi, DIB_RGB_COLORS);
            DeleteObject(bmp);
            DeleteDC(dc);
            ReleaseDC(null_mut(), screen);
            if !ok || n == 0 { return None; }
        }
        for p in bgra.chunks_exact_mut(4) { p[3] = 255; }
        Some(Picture { w: w as u32, h: h as u32, bgra })
    }
    fn act(&self, f: impl FnOnce()) { if (self.front)() { f(); } }
}
impl<F: Fn() -> bool, S: Fn(&str)> Game for Player<F, S> {
    fn look(&mut self, larger: bool) -> Result<Vec<Text>, String> {
        if !(self.front)() { return Err("Stopped, because the game was no longer in front.".into()); }
        let p = self.capture().ok_or("The game's picture could not be read.")?;
        let t = read(&if larger { enlarge(&p) } else { Picture { w: p.w, h: p.h, bgra: p.bgra.clone() } });
        self.last = Some(p);
        if let Ok(t) = &t && self.log.len() < 400_000 { self.log += &format!("LOOK{}\n", t.iter().map(|t| format!(" [{:.3} {:.3} {}]", t.x, t.y, t.s)).collect::<String>()); }
        t
    }
    fn say(&mut self, s: &str) { self.log += &format!("SAY {s}\n"); (self.tell)(s); }
    fn key(&mut self, k: Key) { self.log += &format!("KEY {k:?}\n"); self.act(|| win::press_scan(match k { Key::Left => 0x1E, Key::Right => 0x20, Key::Apply => 0x39, Key::Menu => 0x01, Key::Select => 0x21 })); }
    fn point(&mut self, x: f32, y: f32) { self.log += &format!("POINT {x:.3} {y:.3}\n"); let a = self.area; self.act(|| win::point(a.0 + (x * a.2 as f32) as i32, a.1 + (y * a.3 as f32) as i32)); }
    fn click(&mut self) { self.log += "CLICK\n"; self.act(win::left_click); }
    fn wheel(&mut self, down: bool) { self.act(|| win::mouse(0, 0, if down { -120 } else { 120 }, 0x0800)); }
    fn shape(&self) -> f32 { self.area.3 as f32 / self.area.2.max(1) as f32 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point as at};
    const Q: [&str; 7] = ["Minimum", "Low", "Medium", "High", "Ultra", "Cinematic", "Max"];
    /// A menu that is drawn, read and worked like the real one.
    struct Fake { rows: Vec<(&'static str, &'static str, Vec<&'static str>, usize, bool)>, tab: &'static str, focus: usize, top: usize, mouse: (f32, f32), page: Page, way: Way, looks: usize, keys: bool, applied: Vec<usize> }
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Page { Game, Main, Others, Options, Settings }
    /// How the settings are reached: straight, through one more page, with a confirming key, or not at all.
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Way { Short, Long, Confirm, Lost }
    impl Fake {
        fn new() -> Self {
            let g = |n, at| ("Graphics", n, Q.to_vec(), at, true);
            let mut rows = vec![("Video", "Screen Mode", vec!["Fullscreen", "Borderless"], 1, true), ("Video", "Resolution", vec!["1280X720", "1920X1080"], 1, true), ("Video", "Upscale Mode", vec!["Off", "Intel XeSS 3.0", "NVIDIA DLSS 4.5", "NVIDIA DLSS 4.0", "NVIDIA DLSS 4.5 L", "AMD FSR Upscaling"], 2, true),
                ("Video", "Upscale Resolution", vec!["DLAA", "Quality", "Balanced", "Performance", "Ultra Performance"], 1, true), ("Video", "NVIDIA DLSS Ray Reconstruction", vec!["Off", "On"], 1, true)];
            rows.extend([g("Model Quality", 3), g("Texture Quality", 5), g("Shadow Quality", 2), g("Lighting Quality", 6), g("Reflection Quality", 2), g("Water Quality", 4), g("Foliage Density", 1), g("Volumetric Fog Quality", 5), g("Effect Quality", 5), g("Simulation Quality", 5), g("Post-processing Effect Quality", 4)]);
            rows[5 + 6].4 = false;
            Self { rows, tab: "Video", focus: 0, top: 0, mouse: (0.0, 0.0), page: Page::Game, way: Way::Long, looks: 0, keys: true, applied: vec![] }
        }
        fn shown(&self) -> Vec<usize> { (0..self.rows.len()).filter(|&i| self.rows[i].0 == self.tab).skip(self.top).take(8).collect() }
        fn turn(&mut self, d: i32) { let r = &mut self.rows[self.focus]; if r.4 { r.3 = (r.3 as i32 + d).clamp(0, r.2.len() as i32 - 1) as usize; } }
        fn draw(&self) -> Picture {
            let (w, h) = (1920u32, 1080u32);
            let mut bgra = [22u8, 24, 26, 255].repeat((w * h) as usize);
            let font = FontRef::try_from_slice(include_bytes!("../assets/Barlow-Medium.ttf")).unwrap();
            let mut put = |s: &str, x: f32, y: f32, center: bool| {
                let scale = PxScale::from(27.0);
                let f = font.as_scaled(scale);
                let wide: f32 = s.chars().map(|c| f.h_advance(f.glyph_id(c))).sum();
                let mut x = x * w as f32 - if center { wide / 2.0 } else { 0.0 };
                for c in s.chars() {
                    let id = f.glyph_id(c);
                    if let Some(o) = font.outline_glyph(id.with_scale_and_position(scale, at(x, y * h as f32 + 9.0))) { let b = o.px_bounds().min; o.draw(|gx, gy, a| { let i = (((b.y as u32 + gy) * w + b.x as u32 + gx) * 4) as usize; for k in 0..3 { bgra[i + k] = (bgra[i + k] as f32 * (1.0 - a) + 225.0 * a) as u8; } }); }
                    x += f.h_advance(id);
                }
            };
            if self.page == Page::Game { put("Health", 0.1, 0.9, false); return Picture { w, h, bgra }; }
            for (i, s) in ["Map", "Inventory", "Journal", "Skills", "Others"].iter().enumerate() { put(s, 0.08 + i as f32 * 0.085, 0.036, true); }
            if self.page != Page::Settings {
                if self.page == Page::Others { put(if self.way == Way::Lost { "Extras" } else if self.way == Way::Short { "Settings" } else { "Options" }, 0.08, 0.09, true); put("Notices", 0.165, 0.09, true); }
                if self.page == Page::Options { put("Options", 0.08, 0.09, true); for (i, s) in ["Save/Load Game", "Settings", "Return to Title Screen"].iter().enumerate() { put(s, 0.1, 0.3 + i as f32 * 0.08, false); } }
                return Picture { w, h, bgra };
            }
            for (i, s) in ["Video", "Graphics", "Audio", "Input"].iter().enumerate() { put(s, 0.08 + i as f32 * 0.085, 0.09, true); }
            for (n, &i) in self.shown().iter().enumerate() { let (y, r) = (0.15 + n as f32 * 0.0535, &self.rows[i]); put(r.1, 0.057, y, false); put(r.2[r.3], 0.467, y, true); if i == self.focus { put("<", 0.383, y, true); put(">", 0.55, y, true); } }
            put("GPU:   18.30 ms", 0.7, 0.18, false);
            put("Move      Apply      Default      Close", 0.58, 0.96, false);
            Picture { w, h, bgra }
        }
    }
    impl Game for Fake {
        fn look(&mut self, larger: bool) -> Result<Vec<Text>, String> { self.looks += 1; if self.way == Way::Lost && self.looks > 20 { self.page = Page::Settings; } let p = self.draw(); read(&if larger { enlarge(&p) } else { p }) }
        fn key(&mut self, k: Key) { match k { Key::Menu => self.page = if self.page == Page::Game { Page::Main } else { Page::Game }, Key::Select => if self.page == Page::Options && (self.mouse.1 - 0.38).abs() < 0.03 { self.page = Page::Settings; }, Key::Apply => self.applied = self.rows.iter().map(|r| r.3).collect(), Key::Left if self.keys => self.turn(-1), Key::Right if self.keys => self.turn(1), _ => {} } }
        fn point(&mut self, x: f32, y: f32) { self.mouse = (x, y); if y > 0.12 { let n = ((y - 0.15) / 0.0535).round() as usize; if let Some(&i) = self.shown().get(n) { self.focus = i; } } }
        fn click(&mut self) {
            let (x, y) = self.mouse;
            match self.page {
                Page::Game => panic!("clicked into the game"),
                p if p != Page::Settings => {
                    if (y - 0.036).abs() < 0.02 && (x - 0.42).abs() < 0.03 { self.page = Page::Others; }
                    else if p == Page::Others && (y - 0.09).abs() < 0.02 && x < 0.12 && self.way != Way::Lost { self.page = if self.way == Way::Short { Page::Settings } else { Page::Options }; }
                    else if p == Page::Options && (y - 0.38).abs() < 0.03 { if self.way == Way::Long { self.page = Page::Settings; } }
                    else if p == Page::Options && y > 0.2 { panic!("clicked something else at {x} {y}"); }
                    return;
                }
                _ => {}
            }
            if (y - 0.09).abs() < 0.02 { let i = ((x - 0.08) / 0.085).round() as usize; if i < 2 { self.tab = ["Video", "Graphics"][i]; self.top = 0; } }
            else if (x - 0.383).abs() < 0.02 { self.turn(-1); } else if (x - 0.55).abs() < 0.02 { self.turn(1); }
        }
        fn wheel(&mut self, down: bool) { let n = self.rows.iter().filter(|r| r.0 == self.tab).count().saturating_sub(8); self.top = if down { (self.top + 1).min(n) } else { self.top.saturating_sub(1) }; }
        fn shape(&self) -> f32 { 1080.0 / 1920.0 }
        fn rest(&self, _: u64) {}
    }
    fn goal(tab: &'static str, label: &'static str, values: &[&str], to: usize) -> Goal { Goal { id: label.into(), name: label.into(), tab, label, values: values.iter().map(|s| s.to_string()).collect(), file: vec![], to, only_down: true } }
    fn goals() -> Vec<Goal> {
        let q = ["Minimum", "Low", "Medium", "High", "Ultra", "Cinematic", "Maximum|Max"];
        vec![goal("Video", "Upscale Mode", &["NVIDIA DLSS 4.0", "NVIDIA DLSS 4.5", "NVIDIA DLSS 4.5 L"], 0), goal("Video", "Upscale Resolution", &["Ultra Performance", "Performance", "Balanced", "Quality", "DLAA|Native AA"], 1),
            goal("Video", "NVIDIA DLSS Ray Reconstruction|AMD FSR Ray Regeneration", &["Off", "On"], 0), goal("Graphics", "Lighting Quality", &q, 4), goal("Graphics", "Shadow Quality", &q, 2), goal("Graphics", "Foliage Density", &q, 0), goal("Graphics", "Post-processing Effect Quality", &q, 1), goal("Graphics", "Displacement Scale", &q, 1)]
    }

    #[test]
    fn works_a_menu_by_reading_it() {
        // Keys first; a menu that ignores them is worked through its arrows.
        for (keys, way) in [(true, Way::Long), (false, Way::Short), (true, Way::Confirm), (true, Way::Lost)] {
            let mut f = Fake { keys, way, ..Fake::new() };
            let mut done = vec![];
            run(&mut f, &goals(), &mut done).unwrap();
            let o: Vec<&Outcome> = done.iter().map(|d| &d.1).collect();
            assert!(matches!(o[..], [Outcome::Set(Some(1)), Outcome::Set(Some(3)), Outcome::Set(Some(1)), Outcome::Set(Some(6)), Outcome::Already(2), Outcome::Failed(_), Outcome::Set(Some(4)), Outcome::Failed(_)]), "{o:?}");
            let now = |l: &str| { let r = f.rows.iter().find(|r| r.1 == l).unwrap(); r.2[r.3] };
            assert_eq!([now("Upscale Mode"), now("Upscale Resolution"), now("Lighting Quality"), now("Shadow Quality"), now("Post-processing Effect Quality")], ["NVIDIA DLSS 4.0", "Performance", "Ultra", "Medium", "Low"]);
            // Nothing else was touched, and the menu's own Apply was used.
            assert_eq!([now("Texture Quality"), now("Screen Mode"), now("Resolution"), now("Effect Quality")], ["Cinematic", "Borderless", "1920X1080", "Cinematic"]);
            assert_eq!(f.applied, f.rows.iter().map(|r| r.3).collect::<Vec<_>>());
        }
    }
    #[test]
    fn texts_are_matched_with_care() {
        let v = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(which("NVIDIA DI.SS 4.0", &v(&["NVIDIA DLSS 4.0", "NVIDIA DLSS 4.5"])), Some(0));
        assert_eq!((which("Law", &v(&["Low", "Max"])), which("Performance", &v(&["Ultra Performance", "Performance"])), which("Max", &v(&["High", "Maximum|Max"]))), (None, Some(1), Some(1)));
        assert!(close("Resolution", "Upscale Resolution").is_none() && close("Effect Quality", "Reflection Quality").is_none() && close("Water Quality", "Shadow Quality").is_none() && close("Screen Mode", "Upscale Mode").is_none());
    }
    /// Reads this screen once and says only how much was found: cargo test reads_this_screen -- --ignored --nocapture
    #[test]
    #[ignore]
    fn reads_this_screen() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_F24};
        let mut p = Player::new(|| true, |_| {});
        let (a, t) = (std::time::Instant::now(), p.look(false));
        println!("area {:?}, {} texts in {} ms", p.area, t.unwrap().len(), a.elapsed().as_millis());
        // F24 is on no keyboard and does nothing.
        win::press_scan(0x76);
        println!("key arrived: {}", unsafe { GetAsyncKeyState(VK_F24 as i32) } != 0);
    }
    /// Reads a picture file: VANTA_PICTURE=file cargo test reads_a_picture -- --ignored --nocapture
    #[test]
    #[ignore]
    fn reads_a_picture() {
        let i = image::open(std::env::var("VANTA_PICTURE").unwrap()).unwrap().to_rgba8();
        let p = Picture { w: i.width(), h: i.height(), bgra: i.pixels().flat_map(|p| [p[2], p[1], p[0], 255]).collect() };
        for (n, p) in [("as it is", enlarge(&p)), ("larger", p)].into_iter().rev() {
            let t = read(&p).unwrap();
            println!("{n}: tabs {:?} {:?}", tab(&t, "Video").map(|t| &t.s), tab(&t, "Graphics").map(|t| &t.s));
            for l in ["Upscale Mode", "Upscale Resolution", "Lighting Quality", "Shadow Quality", "Model Quality", "V-Sync", "NVIDIA Reflex"] { println!("  {l}: {:?}", row(&t, l).and_then(|r| value(&t, r))); }
        }
    }
}
