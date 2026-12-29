//! The main window. A separate process, so closing it frees all its memory.
mod account;
mod art;
mod compare;
mod game;
mod info;
mod look;
mod media;
mod more;
mod pad;
mod pages;
mod play;
mod raster;
mod storage;
mod tune;
pub mod setup;
mod window;
use crate::{helper::{self, Service}, analysis::Report, config::{self, Config}, core::{Cmd, spawn_self}, gaming::RunningApp, history::{History, Stats}, library::Game, replay::Clip, state::Live, tray, win};
use egui::*;
use look::*;
use serde::{Serialize, de::DeserializeOwned};
use std::{collections::HashMap, sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU8, Ordering::Relaxed}, mpsc}, thread, time::{Duration, Instant}};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Page { Play, Boost, Mode, Library, Past, Storage, Live, Tune, Overlay, Benchmark, Reports, Network, Replays, Help, Phone, General, SetLook, SetMode, SetOverlay, SetReplays, SetGames, SetKeys, SetMore, Account }
/// Every feature keeps its own settings beside it. The last place is the gear, which has all of them.
const NAV: &[(&str, &[(Page, &str)])] = &[
    ("Home", &[(Page::Play, "Home"), (Page::Boost, "Apps to close"), (Page::Mode, "Gaming mode options")]),
    ("Games", &[(Page::Library, "Installed"), (Page::Past, "Previously played"), (Page::Storage, "Storage")]),
    ("Performance", &[(Page::Live, "Live"), (Page::Tune, "Tune"), (Page::Overlay, "Overlay"), (Page::Benchmark, "Benchmark"), (Page::Reports, "Reports"), (Page::Network, "Network")]),
    ("Replays", &[(Page::Replays, "Replays")]),
    ("AI help", &[(Page::Help, "AI help")]),
    ("Phone", &[(Page::Phone, "Phone")]),
    ("Account", &[(Page::Account, "Account")]),
    ("Settings", &[(Page::General, "General"), (Page::SetLook, "Look and sound"), (Page::SetMode, "Gaming mode"), (Page::SetOverlay, "Overlay settings"), (Page::SetReplays, "Recording"), (Page::SetGames, "Games and artwork"), (Page::SetKeys, "Hotkeys"), (Page::SetMore, "Phone and AI")]),
];

#[derive(Default)]
pub struct Data { pub live: Live, pub games: Vec<Game>, pub reports: Vec<Report>, pub clips: Vec<Clip>, pub apps: Vec<RunningApp>, pub services: Vec<Service>, pub ready: bool, pub cfg: Option<Config>, pub phone_url: Option<String>, pub online: bool, pub history: Arc<History> }

/// Games with their play time, worked out again only when something changed.
#[derive(Default)]
pub struct Shelf { games: Vec<Game>, typed: std::collections::BTreeMap<String, config::OwnTime>, from: Arc<History>, pub stats: HashMap<String, Stats>, pub past: Vec<Game> }
impl Shelf {
    pub fn of(&self, g: &Game) -> Stats { self.stats.get(&g.id).copied().unwrap_or_default() }
    pub fn history(&self) -> &Arc<History> { &self.from }
    /// The installed game played last.
    pub fn latest(&self) -> Option<&Game> { self.games.iter().filter(|g| self.of(g).last > 0).max_by_key(|g| self.of(g).last).or(self.games.first()) }
}

enum Post { Cmd(Cmd), Config(Box<Config>) }

struct Api { agent: ureq::Agent, base: String, token: String }
impl Api {
    fn connect() -> Option<Self> {
        let v: serde_json::Value = config::load("runtime.json")?;
        Some(Self { agent: crate::assistant::agent(5), base: format!("http://127.0.0.1:{}", v["port"]), token: v["token"].as_str()?.into() })
    }
    fn text(&self, p: &str) -> Option<Vec<u8>> {
        let mut r = self.agent.get(format!("{}{p}", self.base)).header("X-Vanta", &self.token).call().ok()?;
        let mut b = vec![];
        std::io::Read::read_to_end(&mut r.body_mut().as_reader(), &mut b).ok()?;
        (r.status() == 200).then_some(b)
    }
    /// The answer, unless it is the same as last time.
    fn news<T: DeserializeOwned>(&self, p: &str, last: &mut Vec<u8>) -> Option<T> {
        let b = self.text(p)?;
        if b == *last { return None; }
        let v = serde_json::from_slice(&b).ok()?;
        *last = b;
        Some(v)
    }
    /// Asks Gemini through the background part, which holds the key.
    fn ask(question: &str, game: Option<&str>) -> Result<String, String> {
        let lost = || "Vanta's background part did not answer. Try again.".to_string();
        let mut a = Self::connect().ok_or_else(lost)?;
        a.agent = crate::assistant::agent(70);
        let mut r = a.agent.post(format!("{}/api/ask", a.base)).header("X-Vanta", &a.token).send_json(serde_json::json!({ "question": question, "game": game })).map_err(|_| lost())?;
        let v: serde_json::Value = r.body_mut().read_json().map_err(|_| lost())?;
        v["answer"].as_str().map(String::from).ok_or_else(|| v["error"].as_str().map_or_else(lost, String::from))
    }
    fn post(&self, p: &str, v: &impl Serialize) { let _ = self.agent.post(format!("{}{p}", self.base)).header("X-Vanta", &self.token).send_json(v); }
}

pub struct App {
    data: Arc<Mutex<Data>>, tx: mpsc::Sender<Post>, page: Page, page_now: Arc<AtomicU8>, hidden: Arc<AtomicBool>,
    pub cfg: Config, edited: Option<Instant>, look: Option<(config::ThemeKind, [u8; 3], config::FontKind)>,
    notice: u32, toast: Option<(String, Instant)>, thumbs: HashMap<String, Option<TextureHandle>>,
    pub fx: play::Fx, pub art: art::Art, pub picked: Arc<Mutex<Option<String>>>, fast: Arc<AtomicBool>,
    hero: Option<(String, TextureHandle, Instant)>, old_hero: Option<TextureHandle>,
    pub chat: Arc<Mutex<Vec<(bool, String)>>>, pub asking: Arc<AtomicBool>, pub question: String, pub osd: Option<(TextureHandle, Instant)>, pub osd_fonts: Option<(ab_glyph::FontVec, ab_glyph::FontVec)>, pub more: bool,
    pub search: String, pub key: String, pub url: (String, String), pub report: Option<String>, pub compare: Option<String>, pub ask_delete: Option<String>,
    pub launchers: Vec<Game>, pub picker: Option<pages::Picker>, pub options: Option<String>, pub pick_for: pages::PickFor, pub rec: Option<usize>, pub ask_reset: bool,
    pub account: account::Form, pub shelf: Shelf, pub infos: info::Infos, pub stage: game::Stage, pub pics: media::Pics, pub open: Option<String>, pub sort: pages::Sort, pub tuned: tune::Tuned, pub views: compare::Compare, pub pad: pad::Pad, pub sizes: storage::Sizes, pub shown: more::Shown, pub models: pages::Models,
}

pub fn run() {
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        if let Some(h) = win::own_window("Vanta") { ShowWindow(h, SW_RESTORE); SetForegroundWindow(h); return; }
    }
    let icon = IconData { rgba: tray::icon_rgba(64), width: 64, height: 64 };
    let view = ViewportBuilder::default().with_title("Vanta").with_inner_size([1240.0, 800.0]).with_min_inner_size([980.0, 660.0]).with_icon(icon);
    window::run(view, App::new);
}

impl App {
    fn new(ctx: &Context) -> Self {
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        thread::spawn(crate::sound::warm);
        // The first frame already needs every font family.
        let cfg: Config = config::load("config.json").unwrap_or_default();
        set_fonts(ctx, cfg.font);

        let data = Arc::new(Mutex::new(Data::default()));
        let (page_now, hidden, fast) = (Arc::new(AtomicU8::new(0)), Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (tx, rx) = mpsc::channel::<Post>();
        thread::spawn(move || for p in rx {
            // Reconnecting each time keeps this working after the core restarts.
            if let Some(a) = Api::connect() { match p { Post::Cmd(c) => a.post("/api/cmd", &c), Post::Config(c) => a.post("/api/config", &c) } }
        });
        let (d, c, pg, hid, fst) = (data.clone(), ctx.clone(), page_now.clone(), hidden.clone(), fast.clone());
        thread::spawn(move || poll(d, c, pg, hid, fst));
        // Lets tests and shortcuts open a given page.
        let page = std::env::var("VANTA_PAGE").ok().and_then(|n| NAV.iter().flat_map(|n| n.1).find(|p| p.1.eq_ignore_ascii_case(&n))).map_or(Page::Play, |p| p.0);
        Self { data, tx, page, page_now, hidden, cfg, edited: None, look: None, notice: u32::MAX, toast: None, thumbs: HashMap::new(),
            fx: Default::default(), art: art::Art::new(ctx), picked: Default::default(), fast,
            hero: None, old_hero: None, chat: Default::default(), asking: Default::default(), question: String::new(), osd: None, osd_fonts: None, more: false,
            search: String::new(), key: String::new(), url: Default::default(), report: None, compare: None, ask_delete: None, launchers: crate::library::launchers(), picker: None, options: None, pick_for: pages::PickFor::Game, rec: None, ask_reset: false,
            account: Default::default(), shelf: Shelf::default(), infos: Default::default(), stage: Default::default(), pics: Default::default(), open: None, sort: pages::Sort::Recent, tuned: Default::default(), views: Default::default(), pad: Default::default(), sizes: Default::default(), shown: Default::default(), models: Default::default() }
    }
    fn shelve(&mut self, d: &Data) {
        if self.page != Page::Past && self.open.is_none() { self.art.drop_past(); }
        if self.open.is_none() || !matches!(self.page, Page::Library | Page::Past) || self.options.is_some() || self.picker.is_some() { self.close_stage(); }
        if Arc::ptr_eq(&self.shelf.from, &d.history) && self.shelf.games == d.games && self.shelf.typed == self.cfg.own_times { return; }
        let h = d.history.clone();
        let mut past = h.all(&d.games);
        let stats: HashMap<String, Stats> = d.games.iter().chain(&past).map(|g| (g.id.clone(), h.stats(g, self.cfg.own_times.get(&g.id)))).collect();
        past.sort_by_key(|g| g.name.to_lowercase());
        art::know(d.games.iter().chain(&past).filter_map(|g| h.art(g).map(|(key, cover, wide, steam)| (g.id.clone(), art::Known { key, cover, wide, steam }))).collect());
        self.shelf = Shelf { games: d.games.clone(), typed: self.cfg.own_times.clone(), from: h, stats, past };
    }
    fn leave_game(&mut self) { self.open = None; self.options = None; self.picker = None; self.views = Default::default(); }
    pub fn cmd(&self, c: Cmd) {
        // This window is in front now and passes that right on, or the game may open behind it.
        if matches!(c, Cmd::Launch { .. }) { unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(u32::MAX); } }
        let _ = self.tx.send(Post::Cmd(c)); }
    pub fn say(&mut self, s: impl Into<String>) { self.toast = Some((s.into(), Instant::now())); }
    pub fn forget_hero(&mut self) { self.hero = None; self.old_hero = None; }
    pub fn changed(&mut self, yes: bool) { if yes { self.edited = Some(Instant::now()); } }

    pub fn thumb(&mut self, ctx: &Context, dir: &str) -> Option<TextureHandle> {
        self.thumbs.entry(dir.into()).or_insert_with(|| {
            let f = std::fs::File::open(std::path::Path::new(dir).join("thumb.png")).ok()?;
            let mut r = png::Decoder::new(std::io::BufReader::new(f)).read_info().ok()?;
            let mut b = vec![0; r.output_buffer_size()?];
            let i = r.next_frame(&mut b).ok()?;
            let size = [i.width as usize, i.height as usize];
            let img = match i.color_type { png::ColorType::Rgb => ColorImage::from_rgb(size, &b[..size[0] * size[1] * 3]), png::ColorType::Rgba => ColorImage::from_rgba_unmultiplied(size, &b[..size[0] * size[1] * 4]), _ => return None };
            Some(ctx.load_texture(dir, img, TextureOptions::LINEAR))
        }).clone()
    }
}

/// Updates the list in place. Sorting by memory each time made rows swap under the pointer.
fn merge(old: &mut Vec<RunningApp>, new: Vec<RunningApp>) {
    for a in old.iter_mut() {
        match new.iter().find(|n| n.exe.eq_ignore_ascii_case(&a.exe)) {
            // Small changes are noise.
            Some(n) => { if a.mb.abs_diff(n.mb) * 10 > a.mb.max(50) { a.mb = n.mb; } a.count = n.count; a.window = n.window; }
            None => a.count = 0,
        }
    }
    for n in new { if !old.iter().any(|a| a.exe.eq_ignore_ascii_case(&n.exe)) { old.push(n); } }
}

fn poll(d: Arc<Mutex<Data>>, ctx: Context, page: Arc<AtomicU8>, hidden: Arc<AtomicBool>, fast: Arc<AtomicBool>) {
    // Pages with live values. The others are drawn again only when something they show has changed.
    let lively = |p: u8| [Page::Play, Page::Live, Page::Tune, Page::Overlay, Page::Benchmark, Page::Network, Page::SetOverlay].iter().any(|x| *x as u8 == p);
    // Behind another window, once a second is enough: the sensors are read that often. During a game even less will do.
    let pause = |game: bool| if fast.load(Relaxed) { 120 } else if ctx.input(|i| i.focused) { 500 } else if game && !lively(page.load(Relaxed)) { 2000 } else { 1000 };
    // The answers of last time, and what the window shows of the live state apart from the values that always move.
    let (mut state, mut games, mut calm, mut drawn) = (vec![], vec![], String::new(), Instant::now());
    let (mut api, mut revs, mut n, mut misses): (Option<Api>, _, u32, u32) = (None, None, 0, 0);
    let mut met = false;
    let (mut playing, mut conf): (bool, Option<Config>) = (false, None);
    let mut stamp = vec![];
    loop {
        // Vanta takes this file away when it quits. After a crash it stays.
        if met && !config::data_dir().join("runtime.json").exists() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            ctx.request_repaint();
            thread::sleep(Duration::from_millis(1500));
            std::process::exit(0);
        }
        if api.is_none() { api = Api::connect(); revs = None; }
        let mut news = false;
        let answer = api.as_ref().and_then(|a| a.text(if hidden.load(Relaxed) { "/api/state?minimized" } else { "/api/state" }));
        // The same answer as last time needs no reading.
        let live = match answer { Some(b) if b == state => Some(None), Some(b) => serde_json::from_slice::<Live>(&b).ok().map(|l| { state = b; Some(l) }), None => None };
        if let (Some(a), Some(new)) = (&api, live) {
            let (reports_rev, clips_rev, game) = match &new { Some(l) => (l.reports_rev, l.clips_rev, l.game.is_some()), None => { let d = d.lock().unwrap(); (d.live.reports_rev, d.live.clips_rev, d.live.game.is_some()) } };
            playing = game;
            misses = 0;
            met = true;
            let is = |p: Page| page.load(Relaxed) == p as u8;
            if revs != Some((reports_rev, clips_rev)) {
                revs = Some((reports_rev, clips_rev));
                news = true;
                let (r, c) = (a.news("/api/reports", &mut vec![]), a.news("/api/clips", &mut vec![]));
                let mut d = d.lock().unwrap(); if let Some(r) = r { d.reports = r; } if let Some(c) = c { d.clips = c; }
            }
            if n % 4 == 0 {
                // Always read: the window takes over what the background part really saved.
                let (c, g): (Option<Config>, Option<Vec<Game>>) = (a.news("/api/config", &mut vec![]), a.news("/api/games", &mut games));
                let ready = c.as_ref().map(|c| helper::ready(c.phone_port));
                let mut d = d.lock().unwrap();
                news |= g.is_some() || c.is_some() && c != conf || ready.is_some_and(|r| r != d.ready);
                if let Some(r) = ready { d.ready = r; }
                if c.is_some() { conf = c.clone(); }
                d.cfg = c;
                if let Some(g) = g { d.games = g; }
            }
            // Read once at the start, then again when Galaxy or our own log changed.
            if stamp.is_empty() || (is(Page::Library) || is(Page::Past)) && n % 10 == 0 {
                let s = History::stamp();
                thread::spawn(crate::epic::update);
                if s != stamp { stamp = s; let h = Arc::new(History::load()); d.lock().unwrap().history = h; news = true; }
            }
            if is(Page::Boost) && n % 6 == 0 { news = true; let (v, s) = (a.news("/api/apps", &mut vec![]), a.news("/api/services", &mut vec![])); let mut d = d.lock().unwrap(); if let Some(v) = v { merge(&mut d.apps, v); } if let Some(s) = s { d.services = s; } }
            if is(Page::Phone) && n % 6 == 0 { news = true; let v: Option<serde_json::Value> = a.news("/api/phone", &mut vec![]); d.lock().unwrap().phone_url = v.and_then(|v| v["url"].as_str().map(String::from)); }
            let mut d = d.lock().unwrap();
            news |= !d.online;
            d.online = true;
            if let Some(l) = new {
                let mut still = l.clone();
                (still.hw, still.net, still.frame_graph, still.latency, still.bottleneck) = Default::default();
                (still.fps, still.low1, still.session_secs) = (0.0, 0.0, 0.0);
                let now = serde_json::to_string(&still).unwrap_or_default();
                news |= now != calm || lively(page.load(Relaxed));
                calm = now;
                d.live = l;
            }
        } else {
            api = None;
            misses += 1;
            news = std::mem::replace(&mut d.lock().unwrap().online, false);
            // Opened without the background part running, or while an old one was still closing.
            if misses % 8 == 4 && misses < 60 { spawn_self("--background"); }
        }
        n = n.wrapping_add(1);
        if hidden.load(Relaxed) { thread::sleep(Duration::from_secs(3)); } else {
            // Dates and the like still move on without any news.
            if news || drawn.elapsed() > Duration::from_secs(4) { drawn = Instant::now(); ctx.request_repaint_after(Duration::from_millis(1)); }
            thread::sleep(Duration::from_millis(pause(playing)));
        }
    }
}

impl window::Pages for App {
    fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.hidden.store(ctx.input(|i| i.viewport().minimized == Some(true)), Relaxed);
        let data = self.data.clone();
        let mut d = data.lock().unwrap();
        // Take outside changes, such as an overlay hotkey, unless the user is mid-edit.
        if self.edited.is_none() && let Some(c) = d.cfg.take() { self.cfg = c; }
        let look = (self.cfg.theme, self.cfg.accent, self.cfg.font);
        if self.look != Some(look) { if self.look.is_none_or(|l| l.2 != look.2) { set_fonts(&ctx, look.2); } self.look = Some(look); Skin::of(&self.cfg).apply(&ctx); }
        if (ctx.zoom_factor() - self.cfg.ui_scale).abs() > 0.001 { ctx.set_zoom_factor(self.cfg.ui_scale); }
        self.art.web.store(self.cfg.art_web, Relaxed);
        // Sent directly: this process may end before the sending thread gets to it.
        if self.cfg.quit_on_close && ctx.input(|i| i.viewport().close_requested()) && let Some(a) = Api::connect() { a.post("/api/cmd", &Cmd::Quit); }
        self.shelve(&d);
        let t = Skin::of(&self.cfg);
        self.fx.step(&d.live, d.online, self.cfg.level(), self.cfg.buzz());
        self.pad_input(&ctx, &d);
        self.fast.store(self.fx.moving(), Relaxed);
        // The old picture stays until the new one is ready, then they cross over.
        let home = self.page == Page::Play;
        let show = match self.cfg.backdrop { config::Backdrop::Off => false, config::Backdrop::Home => home, config::Backdrop::All => true };
        // The overlay page uses the picture as a stand-in for the game.
        if (show || matches!(self.page, Page::Overlay | Page::SetOverlay)) && let Some(g) = self.front(&d).cloned() {
            if self.hero.as_ref().is_none_or(|h| h.0 != g.id) {
                if let Some(x) = self.art.get(&ctx, &g, art::Kind::Hero) { self.old_hero = self.hero.take().map(|h| h.1); self.hero = Some((g.id.clone(), x, Instant::now())); }
                else if self.art.missing(&ctx, &g, art::Kind::Hero) { self.hero = None; self.old_hero = None; }
            }
        }
        // Ctrl+V is built in; many people also use Ctrl+Shift+V.
        if ctx.egui_wants_keyboard_input() && ctx.input(|i| i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(Key::V)) { ctx.send_viewport_cmd(ViewportCommand::RequestPaste); }
        t.backdrop(&ctx);
        if show && let Some((_, x, at)) = &self.hero {
            let k = (at.elapsed().as_secs_f32() / 0.45).min(1.0);
            if k < 1.0 { if let Some(o) = &self.old_hero { t.art(&ctx, o, 1.0 - k, self.cfg.backdrop_strength, home); } ctx.request_repaint(); }
            t.art(&ctx, x, k, self.cfg.backdrop_strength, home);
        }
        if d.online && self.notice != d.live.notice_id {
            if self.notice != u32::MAX && self.cfg.notices { self.toast = Some((d.live.notice.clone(), Instant::now())); }
            self.notice = d.live.notice_id;
        }

        Panel::top("nav").exact_size(74.0).resizable(false).show_separator_line(false).frame(Frame::new().inner_margin(Margin { left: 28, right: 28, top: 14, bottom: 0 })).show(ui, |ui| ui.horizontal(|ui| {
            for (name, pages) in &NAV[..NAV.len() - 1] {
                let on = pages.iter().any(|p| p.0 == self.page);
                let gal = ui.painter().layout_no_wrap(name.to_string(), bold(25.0), t.text);
                let (r, resp) = ui.allocate_exact_size(gal.size() + vec2(24.0, 18.0), Sense::click());
                resp.widget_info(|| WidgetInfo::selected(Role::Tab, true, on, *name));
                let k = ctx.animate_bool(resp.id, on);
                let col = t.dim.lerp_to_gamma(t.text, if resp.hovered() || resp.has_focus() { 1.0 } else { k });
                ui.painter().galley_with_override_text_color(r.min + vec2(12.0, 6.0), gal, col);
                if k > 0.0 { let w = (r.width() - 24.0) * k; ui.painter().rect_filled(Rect::from_center_size(pos2(r.center().x, r.bottom() - 4.0), vec2(w, 3.0)), 1, t.accent); }
                if resp.clicked() { self.page = pages[0].0; self.leave_game(); }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (r, resp) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::click());
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Settings"));
                gear(ui.painter(), r.center(), if NAV[NAV.len() - 1].1.iter().any(|p| p.0 == self.page) { t.accent } else if resp.hovered() || resp.has_focus() { t.text } else { t.dim });
                if resp.on_hover_text("Settings").clicked() { self.page = Page::General; }
                if d.live.update.version > 0 && d.live.game.is_none() && t.primary(ui, "Update").on_hover_text(format!("Vanta {} is ready", d.live.update.version)).clicked() { self.page = Page::General; self.leave_game(); }
                let s = if !d.online { "Connecting" } else if d.live.gaming { "Gaming mode on" } else { "" };
                ui.label(RichText::new(s).font(bold(18.0)).color(if d.live.gaming { t.accent } else { t.dim }));
            });
        }));
        self.page_now.store(self.page as u8, Relaxed);
        let sub = NAV.iter().find(|n| n.1.iter().any(|p| p.0 == self.page)).unwrap().1;
        CentralPanel::default().frame(Frame::new().inner_margin(Margin { left: 28, right: 14, top: 4, bottom: 0 })).show(ui, |ui| {
            if sub.len() > 1 {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.spacing_mut().item_spacing.x = 22.0;
                    for (p, n) in sub {
                        let on = self.page == *p;
                        if ui.add(Label::new(RichText::new(*n).font(bold(19.0)).color(if on { t.accent } else { t.dim })).selectable(false).sense(Sense::click())).on_hover_cursor(CursorIcon::PointingHand).clicked() { self.page = *p; self.leave_game(); }
                    }
                });
                ui.add_space(8.0);
            }
            self.pad_page(ui);
            if self.page == Page::Play { return self.play(ui, &t, &d); }
            ScrollArea::vertical().id_salt((self.page as u8, &self.open, self.options.is_some())).auto_shrink(false).show(ui, |ui| {
                Frame::new().inner_margin(Margin { left: 12, right: 26, bottom: 24, top: 0 }).show(ui, |ui| { ui.set_max_width(ui.available_width().min(1180.0)); self.page(ui, &t, &d); self.pad_scroll(ui); });
            });
        });
        drop(d);
        self.pad_marks(&ctx, &t);

        if let Some((s, at)) = &self.toast {
            if at.elapsed().as_secs() < 5 {
                ctx.request_repaint_after(Duration::from_millis(5010).saturating_sub(at.elapsed()));
                Area::new(Id::unique("toast")).anchor(Align2::RIGHT_TOP, [-28.0, 84.0]).order(Order::Foreground).show(&ctx, |ui| {
                    Frame::new().fill(ui.visuals().window_fill).stroke(Stroke::new(1.0, t.accent)).corner_radius(t.radius.min(10)).inner_margin(14).show(ui, |ui| { ui.set_max_width(420.0); ui.label(s); });
                });
            } else { self.toast = None; }
        }
        if self.edited.is_some_and(|e| e.elapsed() > Duration::from_millis(350)) {
            self.edited = None;
            let _ = self.tx.send(Post::Config(Box::new(self.cfg.clone())));
            // Skip the copy that was read before this change landed.
            self.data.lock().unwrap().cfg = None;
        } else if self.edited.is_some() { ctx.request_repaint_after(Duration::from_millis(120)); }
    }
}

fn gear(p: &Painter, c: Pos2, col: Color32) {
    for i in 0..8 { let a = i as f32 * std::f32::consts::TAU / 8.0; let v = vec2(a.cos(), a.sin()); p.line_segment([c + v * 7.0, c + v * 11.0], Stroke::new(4.2, col)); }
    p.circle_stroke(c, 6.4, Stroke::new(3.2, col));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gaming::Advice;
    #[test]
    fn app_rows_stay_in_place() {
        let app = |e: &str, mb| RunningApp { exe: e.into(), mb, count: 1, window: false, advice: Advice::Unsure, why: String::new() };
        let mut list = vec![app("a.exe", 100), app("b.exe", 99), app("c.exe", 30)];
        merge(&mut list, vec![app("b.exe", 101), app("a.exe", 100), app("d.exe", 400)]);
        assert_eq!(list.iter().map(|a| (a.exe.as_str(), a.mb, a.count)).collect::<Vec<_>>(), [("a.exe", 100, 1), ("b.exe", 99, 1), ("c.exe", 30, 0), ("d.exe", 400, 1)]);
    }
}
