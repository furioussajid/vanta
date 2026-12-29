//! How much room the games take: one bar per drive, then every game, largest first.
use super::{App, Data, Page, art::Kind, look::*, pages::{Lower, line}};
use crate::{config, history::day_text, library::{self, Game, Uninstall}, win};
use egui::*;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs, path::{Path, PathBuf}, sync::{Arc, Mutex}, thread};

#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
struct Size { bytes: u64, at: i64 }
#[derive(Default)]
pub struct Sizes { known: Arc<Mutex<Option<HashMap<String, Size>>>>, busy: Arc<Mutex<Option<String>>>, asked: bool, drives: Vec<(String, u64, u64)>, over: Option<String> }

const FILE: &str = "sizes.json";
/// Six hours: games are updated now and then.
const OLD: i64 = 6 * 3600;

/// Everything in a folder. Links to other places are not followed, or things would count twice.
fn weigh(p: &Path) -> u64 {
    let mut sum = 0;
    for f in fs::read_dir(p).into_iter().flatten().flatten() {
        let (Ok(t), Ok(m)) = (f.file_type(), f.metadata()) else { continue };
        if t.is_symlink() { continue; }
        sum += if t.is_dir() { weigh(&f.path()) } else { m.len() };
    }
    sum
}
fn weigh_game(g: &Game) -> u64 { match library::root(g) { Some(d) => weigh(&d), None => fs::metadata(&g.exe).map_or(0, |m| m.len()) } }
pub fn drive(g: &Game) -> String { let p = if g.dir.is_empty() { &g.exe } else { &g.dir }; p.get(..2).filter(|d| d.ends_with(':')).unwrap_or_default().to_uppercase() }

/// "82 GB", "4.1 GB" or "350 MB".
pub fn size_text(b: u64) -> String { let g = b as f64 / (1u64 << 30) as f64; if g >= 1000.0 { format!("{:.1} TB", g / 1024.0) } else if g >= 9.95 { format!("{g:.0} GB") } else if g >= 0.95 { format!("{g:.1} GB") } else { format!("{:.0} MB", (g * 1024.0).max(1.0)) } }

impl Sizes {
    /// Shows what is known at once and weighs again in the background what is old or new.
    pub fn look(&mut self, ctx: &Context, games: &[Game]) {
        if self.asked || games.is_empty() { return; }
        self.asked = true;
        let mut letters: Vec<String> = games.iter().map(drive).filter(|d| !d.is_empty()).collect();
        letters.sort();
        letters.dedup();
        self.drives = letters.into_iter().filter_map(|d| win::disk_space(&d).map(|(free, all)| (d, free, all))).collect();
        let mut old: HashMap<String, Size> = config::load(FILE).unwrap_or_default();
        old.retain(|id, _| games.iter().any(|g| g.id == *id));
        let now = crate::history::now() as i64;
        let todo: Vec<Game> = games.iter().filter(|g| old.get(&g.id).is_none_or(|s| now - s.at > OLD)).cloned().collect();
        *self.known.lock().unwrap() = Some(old);
        let (known, busy, ctx) = (self.known.clone(), self.busy.clone(), ctx.clone());
        thread::spawn(move || {
            for g in todo {
                *busy.lock().unwrap() = Some(g.name.clone());
                ctx.request_repaint();
                let bytes = weigh_game(&g);
                if let Some(k) = known.lock().unwrap().as_mut() { k.insert(g.id, Size { bytes, at: now }); }
            }
            *busy.lock().unwrap() = None;
            if let Some(k) = &*known.lock().unwrap() { let _ = config::save(FILE, k); }
            ctx.request_repaint();
        });
    }
    pub fn of(&self, id: &str) -> Option<u64> {
        let mut k = self.known.lock().unwrap();
        if k.is_none() { *k = Some(config::load(FILE).unwrap_or_default()); }
        k.as_ref()?.get(id).map(|s| s.bytes).filter(|b| *b > 0)
    }
}

impl App {
    /// Never deletes anything itself: Steam, the game's own uninstaller or the user does. True when something was pressed.
    pub fn uninstall_button(&mut self, ui: &mut Ui, g: &Game) -> bool {
        if self.ask_delete.as_ref() == Some(&g.id) {
            let yes = ui.button(RichText::new("Yes, uninstall").color(HOT)).clicked();
            let no = ui.button("Keep").clicked();
            if yes && let Uninstall::Own(exe, args) = library::uninstall(g) { thread::spawn(move || win::shell_open(&exe, &args, false)); }
            if yes || no { self.ask_delete = None; }
            return yes || no;
        }
        if !ui.button("Uninstall").on_hover_text(if g.store == "Steam" { "Steam asks first" } else { "Starts the game's own uninstaller" }).clicked() { return false; }
        self.uninstall(g);
        true
    }
    pub fn open_folder(&self, g: &Game) { if let Some(f) = library::root(g).or_else(|| Path::new(&g.exe).parent().map(PathBuf::from)) { thread::spawn(move || win::shell_open(&f.to_string_lossy(), "", false)); } }
    pub fn uninstall(&mut self, g: &Game) {
        let (to, args) = match library::uninstall(g) {
            Uninstall::Own(..) => { self.ask_delete = Some(g.id.clone()); return; }
            Uninstall::Steam(id) => (format!("steam://uninstall/{id}"), String::new()),
            Uninstall::Folder(f) => { self.say("This game has no uninstaller. Its folder is shown now, so you can delete it yourself."); ("explorer.exe".into(), format!("/select,\"{}\"", f.display())) }
            Uninstall::List => ("ms-settings:appsfeatures".into(), String::new()),
        };
        thread::spawn(move || win::shell_open(&to, &args, false));
    }

    pub fn storage(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        self.sizes.look(ui.ctx(), &d.games);
        let mut all: Vec<(Game, u64)> = d.games.iter().map(|g| (g.clone(), self.sizes.of(&g.id).unwrap_or(0))).collect();
        // Two entries for the same folder count once.
        let mut seen: Vec<PathBuf> = vec![];
        all.retain(|(g, _)| match library::root(g) { Some(r) => if seen.contains(&r) { false } else { seen.push(r); true }, None => true });
        all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.name.cmp(&b.0.name)));
        if all.is_empty() { return t.dim(ui, "No games here yet. Add one on the Installed page."); }

        ui.add_space(10.0);
        let drives = self.sizes.drives.clone();
        let over = self.sizes.over.take();
        let gap = 34.0;
        let cols = if drives.len() == 4 { 2 } else { drives.len().clamp(1, 3) };
        let w = (ui.available_width() - gap * (cols - 1) as f32) / cols as f32;
        for row in drives.chunks(cols) {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 92.0), Sense::hover());
            for (i, (name, free, whole)) in row.iter().enumerate() {
                let q = Rect::from_min_size(r.min + vec2(i as f32 * (w + gap), 0.0), vec2(w, 92.0));
                let mine: Vec<&(Game, u64)> = all.iter().filter(|(g, _)| drive(g) == *name).collect();
                let games: u64 = mine.iter().map(|x| x.1).sum();
                let p = ui.painter();
                let left = p.text(pos2(q.left(), q.top() + 20.0), Align2::LEFT_CENTER, size_text(games), num(30.0), t.accent);
                p.text(pos2(left.right() + 9.0, q.top() + 24.0), Align2::LEFT_CENTER, format!("of games on {name}"), FontId::proportional(14.0), t.dim);
                p.text(pos2(q.right(), q.top() + 24.0), Align2::RIGHT_CENTER, format!("{} free", size_text(*free)), bold(15.0), if *free * 10 < *whole { WARM } else { t.text });
                // Games first, then everything else on the drive, then what is free.
                let bar = Rect::from_min_size(pos2(q.left(), q.top() + 46.0), vec2(w, 14.0));
                let rad = t.radius.min(7);
                p.rect_filled(bar, rad, t.line.gamma_multiply(0.45));
                let part = |b: u64| w * (b as f64 / (*whole).max(1) as f64) as f32;
                let used = part(whole.saturating_sub(*free));
                p.rect_filled(Rect::from_min_size(bar.min, vec2(used, 14.0)), rad, t.line);
                let mut x = bar.left();
                for (n, (g, b)) in mine.iter().enumerate() {
                    let wide = part(*b).min(bar.left() + used - x);
                    if wide < 0.6 { continue; }
                    let lit = over.as_ref() == Some(&g.id);
                    let c = if lit { t.text } else { t.accent.gamma_multiply((1.0 - n as f32 * 0.13).max(0.34)) };
                    let s = Rect::from_min_size(pos2(x, bar.top()), vec2((wide - 1.5).max(0.8), 14.0));
                    p.rect_filled(if lit { s.expand2(vec2(0.0, 3.0)) } else { s }, if n == 0 && t.radius > 0 { CornerRadius { nw: rad, sw: rad, ne: 0, se: 0 } } else { CornerRadius::ZERO }, c);
                    x += wide;
                }
                p.text(pos2(q.left(), q.top() + 76.0), Align2::LEFT_CENTER, format!("{} for other things, {} in all", size_text(whole.saturating_sub(*free).saturating_sub(games)), size_text(*whole)), FontId::proportional(13.0), t.dim);
            }
        }
        if let Some(b) = self.sizes.busy.lock().unwrap().clone() { t.dim(ui, format!("Looking at {b}")); }
        ui.add_space(8.0);

        let top = all[0].1.max(1);
        for (g, b) in all {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::click());
            if !ui.is_rect_visible(r.expand(120.0)) { continue; }
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Open {}", g.name)));
            let buttons = Rect::from_min_size(pos2(r.right() - 330.0, r.center().y - 16.0), vec2(200.0, 32.0));
            // Also while one of the buttons inside is marked, or it would vanish from under the marking.
            let inside = ui.memory(|m| m.focused()).and_then(|id| ui.ctx().read_response(id)).is_some_and(|f| r.contains(f.rect.center()) && f.rect.height() < r.height());
            let on = resp.hovered() || resp.has_focus() || inside || ui.rect_contains_pointer(r);
            own_mark(ui, &resp);
            let k = ui.ctx().animate_bool(resp.id, on);
            if on { self.sizes.over = Some(g.id.clone()); }
            let p = ui.painter().clone();
            if k > 0.0 { p.rect_filled(r.expand2(vec2(10.0, 0.0)), t.radius.min(12), t.accent.gamma_multiply(0.07 * k)); }
            if resp.has_focus() { p.rect_stroke(r.expand2(vec2(10.0, 0.0)), t.radius.min(12), Stroke::new(1.8, t.accent), StrokeKind::Inside); }
            let pic = Rect::from_min_size(r.min + vec2(0.0, 6.0), vec2(36.0, 54.0));
            let x = self.art.get(ui.ctx(), &g, Kind::Cover);
            match &x {
                Some(x) => { let s = x.resolution_vec2(); let k = (pic.width() / s.x).max(pic.height() / s.y); Image::new(x).uv(Rect::from_center_size(pos2(0.5, 0.5), pic.size() / (s * k))).corner_radius(t.radius.min(5)).paint_at(ui, pic); }
                None => { p.rect_filled(pic, t.radius.min(5), t.card); }
            }
            let left = pic.right() + 16.0;
            let s = self.shelf.of(&g);
            line(ui, &g.name, bold(18.0), t.text, pos2(left, r.top() + 21.0), buttons.left() - left - 20.0);
            line(ui, &if s.last > 0 { format!("Last played {}", day_text(s.last).to_lowercase_first()) } else { "Not played yet".into() }, FontId::proportional(13.0), t.dim, pos2(left, r.top() + 40.0), buttons.left() - left - 20.0);
            // A hairline as long as the game is large, so sizes compare at a glance.
            let long = (r.right() - left) * (b as f64 / top as f64) as f32;
            p.hline(left..=r.right(), r.bottom() - 7.0, Stroke::new(2.0, t.line.gamma_multiply(0.35)));
            if b > 0 { p.hline(left..=left + long.max(2.0), r.bottom() - 7.0, Stroke::new(2.0, t.accent.gamma_multiply(0.55 + 0.45 * k))); }
            p.text(pos2(r.right(), r.center().y - 4.0), Align2::RIGHT_CENTER, if b > 0 { size_text(b) } else { "...".into() }, num(23.0), t.text);
            let mut hit = false;
            if on {
                ui.new_child(UiBuilder::new().max_rect(buttons.translate(vec2(0.0, -4.0))).layout(Layout::right_to_left(Align::Center))).scope(|ui| {
                    hit |= self.uninstall_button(ui, &g);
                    if self.ask_delete.as_ref() != Some(&g.id) && ui.button("Folder").clicked() {
                        hit = true;
                        self.open_folder(&g);
                    }
                });
            }
            if resp.clicked() && !hit { self.page = Page::Library; self.open = Some(g.id.clone()); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sizes_read_well() {
        for (b, s) in [(350u64 << 20, "350 MB"), (4400 << 20, "4.3 GB"), (82 << 30, "82 GB"), (1500 << 30, "1.5 TB"), (0, "1 MB")] { assert_eq!(size_text(b), s); }
        let d = std::env::temp_dir().join(format!("vanta-weigh-{}", std::process::id()));
        fs::create_dir_all(d.join("a/b")).unwrap();
        fs::write(d.join("x"), [0; 100]).unwrap();
        fs::write(d.join("a/b/y"), [0; 23]).unwrap();
        assert_eq!(weigh(&d), 123);
        fs::remove_dir_all(d).unwrap();
    }
}
