//! One function per page.
use super::{App, Data, Page, art::{self, Kind}, look::*};
use crate::{analysis::Report, config::*, core::Cmd, gaming::{Advice, RunningApp}, history::{day_text, length_text}, library::Game, win};
use egui::*;

fn n(v: Option<f32>, unit: &str) -> String { v.map_or("--".into(), |v| format!("{v:.0}{unit}")) }
fn fps(v: f32) -> String { if v > 0.0 { format!("{v:.0}") } else { "--".into() } }
fn time(s: f32) -> String { let s = s as u32; if s >= 3600 { format!("{} h {} min", s / 3600, s / 60 % 60) } else if s >= 60 { format!("{} min", s / 60) } else { format!("{s} s") } }

/// Models Google offers, fetched in the background.
#[derive(Default)]
pub struct Models { asked: bool, list: std::sync::Arc<std::sync::Mutex<Option<Result<Vec<(String, String)>, String>>>> }

impl App {
    pub fn page(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        match self.page {
            Page::Play => {}, Page::Mode => self.mode(ui, t), Page::Library => self.library(ui, t, d), Page::Past => self.past(ui, t, d), Page::Storage => self.storage(ui, t, d), Page::Live => self.live(ui, t, d), Page::Tune => self.tune_page(ui, t, d), Page::Boost => self.boost(ui, t, d), Page::Overlay => self.overlay(ui, t, d),
            Page::Benchmark => self.benchmark(ui, t, d), Page::Reports => self.reports(ui, t, d), Page::Network => self.network(ui, t, d), Page::Replays => self.replays(ui, t, d),
            Page::Phone => self.phone(ui, t, d), Page::Help => self.help(ui, t, d), Page::General => self.general(ui, t, d), Page::Account => self.account_page(ui, t), Page::SetLook => self.look_settings(ui, t),
            Page::SetMode => {
                self.mode(ui, t);
                t.section(ui, "Apps and services", "What closes while you play.", |ui| {
                    t.dim(ui, format!("{} apps and {} Windows services chosen.", self.cfg.apps.len(), self.cfg.services.len()));
                    if ui.button("Choose them").clicked() { self.page = Page::Boost; }
                });
            }
            Page::SetOverlay => self.overlay(ui, t, d), Page::SetReplays => self.record_settings(ui, t), Page::SetGames => self.game_settings(ui, t, d), Page::SetKeys => self.hotkeys(ui, t, d), Page::SetMore => self.more_settings(ui, t),
        }
    }

    /// Shown wherever a feature needs the one-time Windows permission.
    pub fn permission(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        if d.ready { return; }
        t.section(ui, "One permission left", "Asked once by Windows.", |ui| {
            t.dim(ui, "Windows only shares CPU temperature, FPS and input delay with approved programs. Say yes once and Vanta installs a small helper for that. The same step lets your phone connect over Wi-Fi and lets gaming mode pause Windows services.");
            if d.live.setting_up { t.dim(ui, "Waiting for Windows"); } else if t.primary(ui, "Finish setup").clicked() { self.cmd(Cmd::Setup); }
        });
    }

    fn live(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        self.permission(ui, t, d);
        let (l, h) = (&d.live, &d.live.hw);
        t.card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 40.0;
                stat(ui, t, "FPS", fps(l.fps), t.accent);
                stat(ui, t, "1% low", fps(l.low1), t.text);
                stat(ui, t, "Frame time", if l.fps > 0.0 { format!("{:.1} ms", 1000.0 / l.fps) } else { "--".into() }, t.text);
                stat(ui, t, "Input delay", n(l.latency, " ms"), t.text);
                stat(ui, t, "Held back by", if l.fps > 0.0 { l.bottleneck.clone() } else { "--".into() }, t.text);
            });
            if l.frame_graph.len() > 1 { chart(ui, t, 170.0, " ms", &[Line { name: "", col: t.accent, pts: l.frame_graph.iter().map(|v| Some(*v)).collect() }]); }
            else { t.dim(ui, if l.game.is_some() { "Waiting for the first frames." } else { "Start a game to see its frame times." }); }
        });
        t.card(ui, |ui| ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 40.0;
            stat(ui, t, "Processor", format!("{:.0}%", h.cpu), t.text);
            stat(ui, t, "Processor temperature", n(h.cpu_temp, "°C"), warmth(t, h.cpu_temp, self.cfg.cpu_alert));
            stat(ui, t, "Graphics", n(h.gpu, "%"), t.text);
            stat(ui, t, "Graphics temperature", n(h.gpu_temp, "°C"), warmth(t, h.gpu_temp, self.cfg.gpu_alert));
            stat(ui, t, "Graphics clock", n(h.gpu_clock, " MHz"), t.text);
            stat(ui, t, "Graphics power", n(h.gpu_power, " W"), t.text);
            stat(ui, t, "Memory", format!("{:.1} / {:.0} GB", h.ram_used, h.ram_total), t.text);
            stat(ui, t, "Video memory", h.vram_used.zip(h.vram_total).map_or("--".into(), |(u, m)| format!("{u:.1} / {m:.0} GB")), t.text);
        }));
        if d.ready && l.helper && h.cpu_temp.is_none() { t.dim(ui, "CPU temperature also needs the free PawnIO driver from pawnio.eu."); }
    }

    /// Lets the user choose a program file. The answer arrives in `picked`.
    pub fn choose_file(&mut self, ctx: &Context, what: PickFor) {
        self.pick_for = what;
        let (slot, ctx) = (self.picked.clone(), ctx.clone());
        std::thread::spawn(move || if let Some(p) = win::pick_exe() { *slot.lock().unwrap() = Some(p); ctx.request_repaint(); });
    }
    fn take_file(&mut self, ui: &Ui) {
        let dropped = ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_string_lossy().into_owned()));
        if dropped.is_some() { self.pick_for = PickFor::Game; }
        let Some(p) = self.picked.lock().unwrap().take().or(dropped) else { return };
        if !std::path::Path::new(&p).extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) { return; }
        let same = |m: &ManualGame| m.exe.eq_ignore_ascii_case(&p);
        match (self.pick_for, &self.options) {
            (PickFor::Launcher, _) => {
                let name = std::path::Path::new(&p).file_stem().unwrap_or_default().to_string_lossy().into_owned();
                if !self.cfg.own_launchers.iter().any(same) { self.cfg.own_launchers.push(ManualGame { name, exe: p.clone() }); }
            }
            (PickFor::Start, Some(id)) => self.cfg.starts.entry(id.clone()).or_default().program = p.clone(),
            (what, _) => {
                // Added from the page of a game played before: it keeps that name, and with it its history.
                let known = self.open.as_ref().filter(|_| what == PickFor::Past).and_then(|id| self.shelf.past.iter().find(|g| g.id == *id)).map(|g| g.name.clone());
                if known.is_some() { self.open = Some(format!("Manual:{p}")); }
                if !self.cfg.manual_games.iter().any(same) { self.cfg.manual_games.push(ManualGame { name: known.unwrap_or_else(|| crate::library::guess_name(&p)), exe: p.clone() }); }
                // Adding a game that was removed brings it back.
                let id = format!("Manual:{p}");
                self.cfg.removed_games.retain(|r| !r.id.eq_ignore_ascii_case(&id));
            }
        }
        self.changed(true);
    }
    fn all_launchers(&self) -> Vec<Game> { self.launchers.iter().cloned().chain(self.cfg.own_launchers.iter().map(crate::library::own_launcher)).collect() }
    pub fn play_game(&mut self, id: &str) { self.fx.ignite(self.cfg.level(), self.cfg.buzz()); self.options = None; self.open = None; self.page = Page::Play; self.cmd(Cmd::Launch { id: id.into() }); }
    pub fn remove_game(&mut self, g: &Game) {
        self.cfg.removed_games.push(Removed { id: g.id.clone(), name: g.name.clone() });
        self.options = None;
        self.open = None;
        self.changed(true);
        self.say(format!("{} is off this page. Removed games brings it back.", g.name));
    }

    fn library(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        self.take_file(ui);
        if self.picker.is_some() { return self.pick_art(ui, t); }
        if let Some(id) = self.options.clone() {
            match d.games.iter().find(|g| g.id == id) { Some(g) => return self.game_options(ui, t, g), None => self.options = None }
        }
        if let Some(g) = self.opened(d) { return self.game_page(ui, t, d, &g); }
        let (gap, cols, w) = grid(ui);
        let avail = ui.available_width();
        if let Some(g) = self.shelf.latest().cloned() { self.latest(ui, t, &g); ui.add_space(14.0); }
        // Same columns as the covers below, so both read as one page.
        let all = self.all_launchers();
        let own = self.launchers.len();
        let (shown, more): (Vec<_>, Vec<_>) = all.into_iter().enumerate().partition(|(i, g)| *i >= own || self.cfg.launchers.contains(&g.id));
        let shown: Vec<Option<Game>> = shown.into_iter().map(|x| Some(x.1)).chain([None]).collect();
        for row in shown.chunks(cols) {
            let (r, _) = ui.allocate_exact_size(vec2(avail, 62.0), Sense::hover());
            for (i, g) in row.iter().enumerate() {
                let q = Rect::from_min_size(r.min + vec2(i as f32 * (w + gap), 0.0), vec2(w, 62.0));
                let Some(g) = g else { self.add_launcher(ui, t, q, &more); continue };
                let n = d.games.iter().filter(|x| !g.store.is_empty() && x.store == g.store).count();
                let detail = match n { 0 => "Open".to_string(), 1 => "1 game".into(), n => format!("{n} games") };
                match self.launcher(ui, t, g, &detail, q) {
                    Some(true) => if std::path::Path::new(&g.exe).is_file() {
                        self.say(format!("Opening {}", g.name));
                        // Opened from this window, so Windows lets it come to the front.
                        let exe = g.exe.clone();
                        std::thread::spawn(move || win::shell_open(&exe, "", false));
                    } else { self.launchers = crate::library::launchers(); self.say(format!("{} is no longer there", g.name)); },
                    Some(false) => { self.cfg.launchers.retain(|l| *l != g.id); self.cfg.own_launchers.retain(|m| m.exe != g.exe); self.changed(true); }
                    None => {}
                }
            }
        }
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            if t.primary(ui, "Add a game").clicked() { self.choose_file(ui.ctx(), PickFor::Game); }
            field(ui, TextEdit::singleline(&mut self.search).hint_text("Search").desired_width(200.0));
            self.sorting(ui);
            if ui.button("Find new games").clicked() { self.launchers = crate::library::launchers(); self.cmd(Cmd::Rescan); }
            if ui.button("Refresh artwork").on_hover_text("Looks on the web again for games without a picture or description").clicked() { self.art.retry(); self.infos.retry(); self.say(if self.cfg.art_web { "Looking for missing artwork" } else { "Web artwork is off in Settings" }); }
            self.removed(ui, t);
        });
        ui.add_space(10.0);
        let games = self.listed(&d.games);
        self.covers(ui, t, &games, (gap, cols, w), false);
        if d.games.is_empty() { t.dim(ui, "No games here yet. Add one with the button above."); }
    }

    /// Every game with a history, installed or not.
    fn past(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        self.take_file(ui);
        if self.picker.is_some() { return self.pick_art(ui, t); }
        if let Some(g) = self.opened(d) {
            if self.options.is_some() && g.store != "Past" { return self.game_options(ui, t, &g); }
            return self.game_page(ui, t, d, &g);
        }
        let games = self.listed(&self.shelf.past);
        let minutes: u32 = games.iter().map(|g| self.shelf.of(g).minutes).sum();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 40.0;
            stat(ui, t, "Games", games.len().to_string(), t.accent);
            stat(ui, t, "Time played", length_text(minutes), t.text);
            if let Some(g) = games.iter().max_by_key(|g| self.shelf.of(g).minutes).filter(|g| self.shelf.of(g).minutes > 0) { stat(ui, t, "Played most", short(&g.name, 34), t.text); }
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| { field(ui, TextEdit::singleline(&mut self.search).hint_text("Search").desired_width(260.0)); self.sorting(ui); self.removed(ui, t); });
        ui.add_space(10.0);
        let g = grid(ui);
        self.covers(ui, t, &games, g, true);
        if self.shelf.past.is_empty() { t.dim(ui, "Games you play appear here with their play time. Play time from GOG Galaxy is added by itself when Galaxy is installed."); }
        else if games.is_empty() { t.dim(ui, "No game matches the search."); }
    }

    fn opened(&mut self, d: &Data) -> Option<Game> {
        let id = self.open.as_ref()?;
        let g = d.games.iter().chain(&self.shelf.past).find(|g| g.id == *id).cloned();
        if g.is_none() { self.open = None; }
        g
    }
    /// Search, order and removed games applied.
    fn listed(&self, games: &[Game]) -> Vec<Game> {
        let q = self.search.to_lowercase();
        let mut v: Vec<Game> = games.iter().filter(|g| g.name.to_lowercase().contains(&q) && !self.cfg.removed_games.iter().any(|r| r.id == g.id)).cloned().collect();
        match self.sort { Sort::Name => {}, Sort::Recent => v.sort_by_key(|g| -self.shelf.of(g).last), Sort::Most => v.sort_by_key(|g| std::cmp::Reverse(self.shelf.of(g).minutes)) }
        v
    }
    fn sorting(&mut self, ui: &mut Ui) { for (s, n) in [(Sort::Recent, "Recent"), (Sort::Most, "Most played"), (Sort::Name, "Name")] { ui.selectable_value(&mut self.sort, s, n); } }

    fn covers(&mut self, ui: &mut Ui, t: &Skin, games: &[Game], (gap, cols, w): (f32, usize, f32), past: bool) {
        for row in games.chunks(cols) {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), w * 1.5 + 54.0), Sense::hover());
            // Pictures out of sight are not even loaded.
            if !ui.is_rect_visible(r.expand(200.0)) { continue; }
            for (i, g) in row.iter().enumerate() {
                let q = Rect::from_min_size(r.min + vec2(i as f32 * (w + gap), 4.0), vec2(w, w * 1.5));
                let here = g.store != "Past";
                let resp = self.poster(ui, t, g, q);
                if resp.clicked() { self.open = Some(g.id.clone()); }
                resp.context_menu(|ui| {
                    if here && ui.button("Play").clicked() { self.play_game(&g.id); ui.close(); }
                    if here && ui.button("Options").clicked() { self.open = Some(g.id.clone()); self.options = Some(g.id.clone()); ui.close(); }
                    if ui.button("Remove").clicked() { self.remove_game(g); ui.close(); }
                });
                if past && here { badge(ui, t, q.left_top() + vec2(1.0, 1.0), "Installed"); }
                line(ui, &g.name, bold(17.0), t.text, pos2(q.left(), q.bottom() + 17.0), w);
                let s = self.shelf.of(g);
                let s = match (s.minutes, s.last) { (0, 0) => if g.store == "Epic" && !crate::epic::signed_in() { "Play time is on Epic".to_string() } else if past { "No time recorded".into() } else { "Not played yet".into() }, (0, l) => day_text(l), (m, 0) => length_text(m), (m, l) => format!("{}, {}", length_text(m), day_text(l).to_lowercase_first()) };
                line(ui, &s, FontId::proportional(13.0), t.dim, pos2(q.left(), q.bottom() + 37.0), w);
            }
        }
    }

    /// The game played last, large at the top.
    fn latest(&mut self, ui: &mut Ui, t: &Skin, g: &Game) {
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 216.0), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Open {}", g.name)));
        self.banner(ui, t, g, r);
        own_mark(ui, &resp);
        if resp.hovered() || resp.has_focus() { ui.painter().rect_stroke(r, t.radius.min(16), Stroke::new(1.8, t.accent), StrokeKind::Inside); }
        let s = self.shelf.of(g);
        let x = r.left() + 26.0;
        line(ui, if s.last > 0 { "Continue playing" } else { "Ready to play" }, bold(16.0), t.accent, pos2(x, r.bottom() - 136.0), 400.0);
        line(ui, &g.name, hero(34.0), t.text, pos2(x, r.bottom() - 106.0), r.width() * 0.7);
        if s.last > 0 { line(ui, &format!("Last played {}, {} in total", day_text(s.last).to_lowercase_first(), length_text(s.minutes)), FontId::proportional(14.5), t.text, pos2(x, r.bottom() - 74.0), r.width() * 0.6); }
        let mut hit = false;
        ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(pos2(x, r.bottom() - 56.0), vec2(300.0, 36.0)))).scope(|ui| ui.horizontal(|ui| {
            if t.primary(ui, "Play").clicked() { hit = true; self.play_game(&g.id); }
            if ui.button("Game page").clicked() { hit = true; self.open = Some(g.id.clone()); }
        }));
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !hit { self.open = Some(g.id.clone()); }
    }

    fn removed(&mut self, ui: &mut Ui, t: &Skin) {
        if !self.cfg.removed_games.is_empty() {
            let b = ui.button(format!("Removed games ({})", self.cfg.removed_games.len()));
            let mut back = None;
            Popup::menu(&b).show(|ui| {
                ui.set_min_width(230.0);
                t.dim(ui, "Click one to bring it back.");
                ScrollArea::vertical().max_height(320.0).show(ui, |ui| for (i, r) in self.cfg.removed_games.iter().enumerate() { if ui.button(&r.name).clicked() { back = Some(i); } });
            });
            if let Some(i) = back { self.cfg.removed_games.remove(i); self.changed(true); }
        }
    }

    /// Everything about one game: how it starts, its name and picture.
    fn game_options(&mut self, ui: &mut Ui, t: &Skin, g: &Game) {
        ui.horizontal(|ui| {
            if ui.button("Back").clicked() { self.options = None; }
            ui.label(RichText::new(&g.name).font(bold(28.0)));
        });
        let launchers = self.all_launchers();
        // Galaxy can also start games that were added to it by hand.
        let in_galaxy = self.shelf.history().record(g).is_some_and(|p| !p.exe.is_empty() && crate::library::game_exe(g, &self.cfg.starts.get(&g.id).cloned().unwrap_or_default()).is_some_and(|e| e.eq_ignore_ascii_case(&p.exe)));
        let knows = |l: &str| crate::library::knows(l, g) || l == "Launcher:goggalaxy" && in_galaxy;
        let old = self.cfg.starts.get(&g.id).cloned().unwrap_or_default();
        let mut s = old.clone();
        let by_store = matches!(g.store.as_str(), "Steam" | "Epic");
        t.section(ui, "Start", "What a click on the game does.", |ui| {
            let normal = match g.store.as_str() { "Steam" => "Through Steam", "Epic" => "Through Epic Games", _ => "The game itself" };
            let mut ways = vec![(StartBy::Normal, normal)];
            if by_store { ways.push((StartBy::Game, "The game itself")); }
            if !launchers.is_empty() { ways.push((StartBy::Launcher, "Through a launcher")); }
            ways.push((StartBy::Program, "Another program"));
            choice(ui, "Start with", &mut s.by, &ways);
            if s.by == StartBy::Launcher {
                if !launchers.iter().any(|l| l.id == s.launcher) { s.launcher = launchers.iter().find(|l| knows(&l.id)).or(launchers.iter().find(|l| l.id == "Launcher:goggalaxy")).unwrap_or(&launchers[0]).id.clone(); }
                ui.horizontal_top(|ui| { cell(ui, 130.0, "Launcher"); ui.horizontal_wrapped(|ui| for l in &launchers { if ui.selectable_label(s.launcher == l.id, &l.name).clicked() { s.launcher = l.id.clone(); } }); });
                let name = launchers.iter().find(|l| l.id == s.launcher).map_or("", |l| &l.name);
                t.dim(ui, if knows(&s.launcher) { format!("{name} starts the game{}.", if s.launcher == "Launcher:goggalaxy" { " and counts the time" } else { "" }) } else { format!("Opens {name} first, then the game. {name} does not have this copy in its library, so it cannot start it by itself.") });
            }
            let known = s.by == StartBy::Launcher && knows(&s.launcher);
            // The normal way needs no file, and neither does a launcher that knows the game.
            if s.by == StartBy::Program || s.by == StartBy::Game || s.by == StartBy::Launcher && !known {
                ui.horizontal(|ui| {
                    cell(ui, 130.0, if s.by == StartBy::Program { "Program" } else { "Game file" });
                    if ui.button("Choose").clicked() { self.choose_file(ui.ctx(), PickFor::Start); }
                    let file = if s.by == StartBy::Program { Some(s.program.clone()).filter(|p| !p.is_empty()) } else { crate::library::game_exe(g, &s) };
                    ui.add(Label::new(RichText::new(file.as_deref().unwrap_or("Not chosen yet")).color(if file.is_some() { t.text } else { WARM })).truncate());
                });
            }
            // Links to Epic and Galaxy take no arguments of the user's own.
            if known || s.by == StartBy::Normal && g.store == "Epic" { t.dim(ui, "Set arguments for this game inside the launcher, or choose another way to start it."); }
            else {
                ui.horizontal(|ui| { cell(ui, 130.0, "Arguments"); field(ui, TextEdit::singleline(&mut s.args).hint_text("For example -windowed").desired_width(420.0)); });
                if s.by == StartBy::Program { t.dim(ui, "Write {game} where the path of the game's file should go."); }
            }
            if t.primary(ui, "Save and play").clicked() {
                // Sent first, so the game starts the way shown here.
                self.cfg.starts.insert(g.id.clone(), s.clone());
                self.edited = None;
                let _ = self.tx.send(super::Post::Config(Box::new(self.cfg.clone())));
                self.play_game(&g.id);
            }
        });
        if s != old {
            // The program of one way means nothing to the others.
            if s.by != old.by && (s.by == StartBy::Program || old.by == StartBy::Program) { s.program.clear(); }
            if s == Start::default() { self.cfg.starts.remove(&g.id); } else { self.cfg.starts.insert(g.id.clone(), s); }
            self.changed(true);
        }
        t.section(ui, "Name and picture", "", |ui| {
            if let Some(m) = self.cfg.manual_games.iter_mut().find(|m| g.store == "Manual" && m.exe == g.dir) {
                let hit = ui.horizontal(|ui| { cell(ui, 130.0, "Name"); field(ui, TextEdit::singleline(&mut m.name).desired_width(300.0)).changed() }).inner;
                if hit { self.edited = Some(std::time::Instant::now()); }
            }
            if ui.button("Change artwork").clicked() { self.picker = Some(Picker::new(ui.ctx(), g, Kind::Cover)); }
        });
        t.section(ui, "Play time", "Sessions played from now on are added to it.", |ui| {
            let s = self.shelf.of(g);
            t.dim(ui, if s.minutes > 0 { format!("{}, {}.", length_text(s.minutes), s.source()) } else { "Nothing known yet.".into() });
            if g.store == "Epic" { self.epic_account(ui, t); }
            if !s.steam && !s.epic {
                let id = Id::unique(("hours", &g.id));
                let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default();
                ui.horizontal(|ui| {
                    cell(ui, 130.0, "Hours played");
                    if field(ui, TextEdit::singleline(&mut text).hint_text("For example 30").desired_width(130.0)).changed() { ui.data_mut(|d| d.insert_temp(id, text.clone())); }
                    let hours = text.trim().replace(',', ".").parse::<f32>().ok().filter(|h| (0.0..=100_000.0).contains(h));
                    if ui.add_enabled(hours.is_some(), Button::new("Set")).clicked() && let Some(h) = hours {
                        self.cfg.own_times.insert(g.id.clone(), OwnTime { minutes: (h * 60.0).round() as u32, at: crate::history::now() });
                        ui.data_mut(|d| d.remove::<String>(id));
                        self.changed(true);
                    }
                    if self.cfg.own_times.contains_key(&g.id) && ui.button("Clear").clicked() { self.cfg.own_times.remove(&g.id); self.changed(true); }
                });
            }
        });
        t.section(ui, "Remove", "The game stays installed.", |ui| if ui.button("Remove from Vanta").clicked() { self.remove_game(g); });
    }

    /// Signing in to Epic for its play times.
    fn epic_account(&mut self, ui: &mut Ui, t: &Skin) {
        let (on, times) = (crate::epic::signed_in(), crate::epic::times());
        ui.horizontal(|ui| {
            if on && !times.expired { ui.label("Epic Games is connected"); if ui.button("Disconnect").clicked() { crate::epic::sign_out(); } }
            else if t.primary(ui, if times.expired { "Sign in to Epic again" } else { "Connect Epic Games" }).clicked() { crate::core::spawn_self("--epic-sign-in"); }
        });
        if !on { t.dim(ui, "You sign in on Epic's own page. Vanta does not see your password and only reads play times."); }
    }

    /// A store app: its icon, name and how many of its games are here. True: open it. False: take it off the page.
    fn launcher(&mut self, ui: &mut Ui, t: &Skin, g: &Game, detail: &str, r: Rect) -> Option<bool> {
        let resp = ui.interact(r, Id::unique(("launcher", &g.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Open {}", g.name)));
        // Stays lit while the pointer is on the small cross.
        let over = ui.rect_contains_pointer(r);
        let k = ui.ctx().animate_bool(resp.id, over || resp.has_focus());
        let shape = if resp.is_pointer_button_down_on() { r.shrink(2.0) } else { r };
        let fill = if t.kind == ThemeKind::Glass { Color32::from_rgba_unmultiplied(90, 104, 150, 150) } else { t.card };
        ui.painter().rect(shape, t.radius.min(12), fill.lerp_to_gamma(t.accent, 0.10 * k), Stroke::new(1.0 + 0.8 * k, t.line.lerp_to_gamma(t.accent, k)), StrokeKind::Inside);
        if let Some(x) = self.art.get(ui.ctx(), g, Kind::Icon) { Image::new(&x).paint_at(ui, Rect::from_center_size(pos2(r.left() + 30.0, r.center().y), Vec2::splat(34.0))); }
        let x = r.left() + 57.0;
        for (s, font, col, y) in [(g.name.as_str(), bold(17.0), t.text, -9.0), (detail, FontId::proportional(13.0), t.dim, 11.0)] { line(ui, s, font, col, pos2(x, r.center().y + y), r.right() - 8.0 - x); }
        let mut gone = false;
        resp.context_menu(|ui| if ui.button("Remove from this page").clicked() { gone = true; ui.close(); });
        own_mark(ui, &resp);
        let off = Id::unique(("launcher off", &g.id));
        if over || resp.has_focus() || ui.memory(|m| m.has_focus(off)) {
            let c = Rect::from_center_size(pos2(r.right() - 15.0, r.top() + 15.0), Vec2::splat(22.0));
            let b = ui.interact(c, off, Sense::click()).on_hover_text("Remove from this page");
            b.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Remove {}", g.name)));
            let hot = b.hovered();
            if hot { ui.painter().circle_filled(c.center(), 10.0, t.line); }
            let s = Stroke::new(1.8, if hot { t.text } else { t.dim });
            for y in [-1.0, 1.0] { ui.painter().line_segment([c.center() + vec2(-3.8, -3.8 * y), c.center() + vec2(3.8, 3.8 * y)], s); }
            gone |= b.clicked();
        }
        if gone { Some(false) } else { resp.clicked().then_some(true) }
    }
    /// The last tile: puts another launcher on the page.
    fn add_launcher(&mut self, ui: &mut Ui, t: &Skin, r: Rect, more: &[(usize, Game)]) {
        let resp = ui.interact(r, Id::unique("add launcher"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Add a launcher"));
        own_mark(ui, &resp);
        let k = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
        let col = t.dim.lerp_to_gamma(t.text, k);
        ui.painter().rect_stroke(r, t.radius.min(12), Stroke::new(1.0 + 0.8 * k, t.line.gamma_multiply(0.7).lerp_to_gamma(t.accent, k)), StrokeKind::Inside);
        let c = pos2(r.left() + 30.0, r.center().y);
        for v in [vec2(8.0, 0.0), vec2(0.0, 8.0)] { ui.painter().line_segment([c - v, c + v], Stroke::new(2.0, col)); }
        line(ui, "Add launcher", bold(17.0), col, pos2(r.left() + 57.0, r.center().y), r.width() - 65.0);
        let (mut add, mut other) = (None, false);
        Popup::menu(&resp).show(|ui| {
            ui.set_min_width(200.0);
            for (_, g) in more { if ui.button(&g.name).clicked() { add = Some(g.id.clone()); } }
            if !more.is_empty() { ui.separator(); }
            other = ui.button("Choose a program").clicked();
        });
        if let Some(id) = add { self.cfg.launchers.push(id); self.changed(true); }
        if other { self.choose_file(ui.ctx(), PickFor::Launcher); }
    }

    fn boost(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        self.permission(ui, t, d);
        let mut hit = false;
        let listed = |c: &Config, exe: &str| c.apps.iter().any(|a| a.exe.eq_ignore_ascii_case(exe));
        let close: Vec<&RunningApp> = d.apps.iter().filter(|a| a.advice == Advice::Close && a.count > 0).collect();
        let mb: u32 = close.iter().map(|a| a.mb).sum();
        let fresh = close.iter().filter(|a| !listed(&self.cfg, &a.exe)).count() + d.services.iter().filter(|s| s.suggested && s.running && !self.cfg.services.contains(&s.name)).count();
        t.card(ui, |ui| {
            if d.apps.is_empty() { t.title(ui, "Looking at what is running"); return; }
            ui.label(RichText::new(format!("{:.1} GB of memory can be freed", mb as f32 / 1024.0)).font(bold(40.0)));
            t.dim(ui, format!("{} apps are safe to close while you play. Everything closed or paused here comes back when gaming mode ends.", close.len()));
            ui.horizontal(|ui| {
                if fresh > 0 {
                    if t.primary(ui, "Use all suggestions").clicked() {
                        for a in &close { if !listed(&self.cfg, &a.exe) { self.cfg.apps.push(CloseApp { exe: a.exe.clone(), force: false }); } }
                        for s in d.services.iter().filter(|s| s.suggested && s.running) { if !self.cfg.services.contains(&s.name) { self.cfg.services.push(s.name.clone()); } }
                        hit = true;
                    }
                } else { ui.label(RichText::new("All suggestions are on").font(bold(18.0)).color(t.accent)); }
                if (!self.cfg.apps.is_empty() || !self.cfg.services.is_empty()) && ui.button("Clear").clicked() { self.cfg.apps.clear(); self.cfg.services.clear(); hit = true; }
            });
            ui.add_space(4.0);
            hit |= toggle(ui, t, &mut self.cfg.reopen, "Open the apps again afterwards", "");
        });
        let gone: Vec<RunningApp> = self.cfg.apps.iter().filter(|c| !d.apps.iter().any(|a| a.exe.eq_ignore_ascii_case(&c.exe))).map(|c| RunningApp { exe: c.exe.clone(), mb: 0, count: 0, window: false, advice: Advice::Close, why: "Not running now".into() }).collect();
        for (title, note, want) in [("Suggested to close", "Media, chat and download apps are closed even if they refuse. Apps that may hold unsaved work are left open.", Advice::Close), ("Up to you", "Turn on anything you do not need while playing.", Advice::Unsure), ("Better left open", "These help while you play, or belong to another app.", Advice::Keep)] {
            let rows: Vec<&RunningApp> = d.apps.iter().chain(&gone).filter(|a| a.advice == want && (want != Advice::Unsure || a.mb >= 25 || a.window || listed(&self.cfg, &a.exe))).collect();
            if rows.is_empty() { continue; }
            t.section(ui, title, note, |ui| {
                for a in rows {
                    let i = self.cfg.apps.iter().position(|c| c.exe.eq_ignore_ascii_case(&a.exe));
                    let mut on = i.is_some();
                    ui.push_id(&a.exe, |ui| ui.horizontal(|ui| {
                        if switch(ui, t, &mut on, &a.exe) { hit = true; if on { self.cfg.apps.push(CloseApp { exe: a.exe.clone(), force: false }); } else if let Some(i) = i { self.cfg.apps.remove(i); } }
                        cell(ui, 185.0, RichText::new(a.exe.trim_end_matches(".exe").trim_end_matches(".Root")).font(bold(18.0)));
                        cell(ui, 70.0, RichText::new(if a.count > 0 { format!("{} MB", a.mb) } else { "Closed".into() }).color(t.dim));
                        cell(ui, 290.0, RichText::new(&a.why).color(t.dim));
                        if on && let Some(c) = self.cfg.apps.iter_mut().find(|c| c.exe.eq_ignore_ascii_case(&a.exe)) { hit |= ui.checkbox(&mut c.force, "Even with unsaved work").changed(); }
                    }));
                }
            });
        }
        t.section(ui, "Windows services", "Paused, then started again. Security, sound, network and Windows Update are never touched.", |ui| {
            for s in &d.services {
                let mut on = self.cfg.services.contains(&s.name);
                ui.push_id(&s.name, |ui| ui.horizontal(|ui| {
                    if switch(ui, t, &mut on, &s.label) { hit = true; if on { self.cfg.services.push(s.name.clone()); } else { self.cfg.services.retain(|x| *x != s.name); } }
                    cell(ui, 185.0, RichText::new(&s.label).font(bold(18.0)));
                    cell(ui, 70.0, RichText::new(if s.running { "Running" } else { "Off" }).color(t.dim));
                    ui.label(RichText::new(&s.why).color(t.dim));
                }));
            }
        });
        self.changed(hit);
    }

    fn mode(&mut self, ui: &mut Ui, t: &Skin) {
        let mut h = false;
        let c = &mut self.cfg;
        t.section(ui, "When", "", |ui| {
            h |= toggle(ui, t, &mut c.auto_detect, "Turn on when a game starts", "");
            h |= toggle(ui, t, &mut c.auto_off, "Turn off when the game closes", "Also when you turned it on yourself before playing.");
            h |= toggle(ui, t, &mut c.autostart, "Start Vanta with Windows", "Needed for games to be noticed after a restart.");
        });
        t.section(ui, "What changes", "Everything goes back afterwards.", |ui| {
            h |= toggle(ui, t, &mut c.set_power, "High performance power plan", "");
            h |= toggle(ui, t, &mut c.set_game_mode, "Windows Game Mode", "");
            h |= toggle(ui, t, &mut c.disable_dvr, "Turn off Game DVR background recording", "");
            h |= toggle(ui, t, &mut c.net_tune, "Tune the network", "Turns off Wi-Fi power saving and clears the DNS cache.");
            h |= toggle(ui, t, &mut c.close_apps, "Close the apps I chose", "");
        });
        t.section(ui, "Anti-cheat", "Automatic covers Fortnite, FC 26 and other known games.", |ui| {
            h |= choice(ui, "Mode", &mut c.anti_cheat, &[(AntiCheat::Auto, "Automatic"), (AntiCheat::On, "Always on"), (AntiCheat::Off, "Off")]);
            t.dim(ui, "While on, Vanta does not draw through RTSS and the phone cannot move the mouse or type in the game.");
        });
        t.section(ui, "Afterwards", "When gaming mode turns off.", |ui| {
            h |= toggle(ui, t, &mut c.reopen, "Open the closed apps again", "");
            if c.reopen { h |= choice(ui, "Open them", &mut c.reopen_as, &[(ReopenAs::Minimized, "Minimized"), (ReopenAs::AsBefore, "The way they were")]); }
            if c.reopen { t.dim(ui, "Apps that were only in the tray go back to the tray."); }
        });
        self.changed(h);
    }

    /// The real overlay drawn over the current game's art, so changes show at once.
    fn overlay_preview(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        if self.osd.as_ref().is_none_or(|o| o.1.elapsed().as_millis() > 400) {
            if self.osd_fonts.is_none() { self.osd_fonts = crate::overlay::fonts(); }
            let Some((f, b)) = &self.osd_fonts else { return };
            let mut l = d.live.clone();
            if l.fps <= 0.0 { l.fps = 141.0; l.low1 = 98.0; l.latency = Some(24.0); l.bottleneck = "GPU".into(); l.helper = true; l.frame_graph = (0..160).map(|i| 7.0 + if i % 53 == 0 { 9.0 } else { (i * 7 % 5) as f32 * 0.4 }).collect(); }
            let m = crate::overlay::draw(&self.cfg, &l, f, b);
            let img = ColorImage::from_rgba_premultiplied([m.width() as usize, m.height() as usize], m.data());
            self.osd = Some((ui.ctx().load_texture("osd", img, TextureOptions::LINEAR), std::time::Instant::now()));
        }
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 300.0), Sense::hover());
        ui.painter().rect_filled(r, t.radius.min(12), t.card);
        if let Some((_, x, _)) = &self.hero {
            let s = x.resolution_vec2();
            let k = (r.width() / s.x).max(r.height() / s.y);
            Image::new(x).uv(Rect::from_center_size(pos2(0.5, 0.45), r.size() / (s * k))).corner_radius(t.radius.min(12)).paint_at(ui, r);
        }
        if let Some((x, _)) = &self.osd {
            let s = x.resolution_vec2();
            let s = s * (276.0 / s.y).min(1.0);
            let c = self.cfg.overlay_corner;
            let at = pos2(if matches!(c, Corner::TopLeft | Corner::BottomLeft) { r.left() + 12.0 } else { r.right() - 12.0 - s.x }, if matches!(c, Corner::TopLeft | Corner::TopRight) { r.top() + 12.0 } else { r.bottom() - 12.0 - s.y });
            ui.painter().image(x.id(), Rect::from_min_size(at, s), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
    }

    fn overlay(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        self.permission(ui, t, d);
        self.overlay_preview(ui, t, d);
        let mut hit = false;
        let c = &mut self.cfg;
        t.section(ui, "Overlay", "Shown on top of your game.", |ui| {
            hit |= toggle(ui, t, &mut c.overlay_auto, "Open with every game", &format!("Off: it stays closed until you press {}.", c.key_overlay));
            hit |= choice(ui, "Style", &mut c.overlay_style, &[(OverlayStyle::Minimal, "Minimal"), (OverlayStyle::Compact, "Compact"), (OverlayStyle::Full, "Full")]);
            hit |= choice(ui, "Corner", &mut c.overlay_corner, &[(Corner::TopLeft, "Top left"), (Corner::TopRight, "Top right"), (Corner::BottomLeft, "Bottom left"), (Corner::BottomRight, "Bottom right")]);
            ui.horizontal(|ui| { cell(ui, 130.0, "Size"); hit |= ui.add(Slider::new(&mut c.overlay_scale, 0.7..=2.0).fixed_decimals(1)).changed(); });
            ui.horizontal(|ui| { cell(ui, 130.0, "Background"); hit |= ui.add(Slider::new(&mut c.overlay_opacity, 0.2..=1.0).fixed_decimals(1)).changed(); });
            hit |= toggle(ui, t, &mut c.overlay_in_clips, "Show the overlay in saved replays", "");
        });
        t.section(ui, "What it shows", "Click to turn an item on or off.", |ui| ui.horizontal_wrapped(|ui| for n in OVERLAY_ITEMS {
            if ui.selectable_label(c.shows(n), *n).clicked() { if c.shows(n) { c.overlay_hide.push(n.to_string()); } else { c.overlay_hide.retain(|x| x != n); } hit = true; }
        }));
        t.section(ui, "Drawn by", "Automatic suits nearly every game.", |ui| {
            hit |= choice(ui, "Engine", &mut c.overlay_engine, &[(OverlayEngine::Auto, "Automatic"), (OverlayEngine::Window, "Vanta"), (OverlayEngine::Rtss, "RTSS")]);
            t.dim(ui, "Exclusive fullscreen can hide Vanta's overlay. If that happens, use borderless or windowed mode in the game. Automatic uses RTSS there if you have it running.");
        });
        self.changed(hit);
        t.section(ui, "Heat alerts", "The overlay turns red above these.", |ui| {
            if ui.button("Show on my screen for 12 seconds").clicked() { self.cmd(Cmd::Preview); }
            let mut h = toggle(ui, t, &mut self.cfg.alerts, "Warn me about heat", "");
            ui.horizontal(|ui| { cell(ui, 130.0, "CPU hot at"); h |= ui.add(Slider::new(&mut self.cfg.cpu_alert, 60.0..=105.0).suffix(" °C").fixed_decimals(0)).changed(); });
            ui.horizontal(|ui| { cell(ui, 130.0, "GPU hot at"); h |= ui.add(Slider::new(&mut self.cfg.gpu_alert, 60.0..=105.0).suffix(" °C").fixed_decimals(0)).changed(); });
            t.dim(ui, format!("Now: CPU {}, GPU {}", n(d.live.hw.cpu_temp, " °C"), n(d.live.hw.gpu_temp, " °C")));
            self.changed(h);
        });
    }

    fn benchmark(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        t.card(ui, |ui| {
            match d.live.bench_left {
                Some(s) => { ui.label(RichText::new(format!("{s:.0} s left")).font(num(30.0)).color(t.accent)); ui.add(ProgressBar::new(1.0 - s / self.cfg.bench_secs as f32).fill(t.accent)); }
                None => { t.dim(ui, format!("Play the same scene each time for a fair comparison. In game, press {}.", self.cfg.key_bench)); }
            }
            ui.horizontal(|ui| {
                if t.primary(ui, if d.live.bench_left.is_some() { "Stop" } else { "Start" }).clicked() { self.cmd(Cmd::Bench); }
                let h = ui.add(Slider::new(&mut self.cfg.bench_secs, 10..=300).suffix(" s")).changed();
                self.changed(h);
            });
        });
        let list: Vec<&Report> = d.reports.iter().filter(|r| r.benchmark).collect();
        if list.is_empty() { t.dim(ui, "No benchmarks yet."); return; }
        let pick = |ui: &mut Ui, label: &str, v: &mut Option<String>, def: usize| -> usize {
            let i = v.as_ref().and_then(|id| list.iter().position(|r| r.id == *id)).unwrap_or(def.min(list.len() - 1));
            ComboBox::from_label(label).width(300.0).selected_text(format!("{}  {}", list[i].game, list[i].when)).show_ui(ui, |ui| for r in &list { ui.selectable_value(v, Some(r.id.clone()), format!("{}  {}", r.game, r.when)); });
            i
        };
        let (a, b) = ui.horizontal(|ui| (pick(ui, "Result", &mut self.report, 0), pick(ui, "Compared with", &mut self.compare, 1))).inner;
        let (r, o) = (list[a], list[b]);
        if a != b {
            t.card(ui, |ui| Grid::new("cmp").num_columns(4).spacing([48.0, 8.0]).show(ui, |ui| {
                for h in ["", "Before", "After", "Change"] { ui.label(RichText::new(h).color(t.dim)); }
                ui.end_row();
                let rows = [("Average FPS", Some(o.fps), Some(r.fps), true), ("1% low", Some(o.low1), Some(r.low1), true), ("0.1% low", Some(o.low01), Some(r.low01), true), ("Slow frames (99%), ms", Some(o.p99_ms), Some(r.p99_ms), false),
                    ("Input delay, ms", o.latency, r.latency, false), ("CPU max, °C", o.cpu_temp_max, r.cpu_temp_max, false), ("GPU max, °C", o.gpu_temp_max, r.gpu_temp_max, false)];
                for (name, x, y, up) in rows {
                    ui.label(name); ui.label(n(x, "")); ui.label(RichText::new(n(y, "")).font(num(16.0)));
                    match x.zip(y).filter(|(x, _)| *x > 0.0) {
                        Some((x, y)) => { let p = (y / x - 1.0) * 100.0; ui.label(RichText::new(format!("{p:+.1}%")).color(if p.abs() < 1.0 { t.dim } else if (p > 0.0) == up { Color32::from_rgb(92, 224, 150) } else { HOT })); }
                        None => { ui.label("--"); }
                    }
                    ui.end_row();
                }
            }));
        }
        self.detail(ui, t, r);
    }

    fn reports(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        if d.reports.is_empty() { t.dim(ui, "Play for at least a minute and a report appears here."); return; }
        let i = self.report.as_ref().and_then(|id| d.reports.iter().position(|r| r.id == *id)).unwrap_or(0);
        ComboBox::from_id_salt("rep").width(420.0).selected_text(format!("{}  {}", d.reports[i].game, d.reports[i].when)).show_ui(ui, |ui| for r in &d.reports {
            ui.selectable_value(&mut self.report, Some(r.id.clone()), format!("{}  {}{}", r.game, r.when, if r.benchmark { "  (benchmark)" } else { "" }));
        });
        self.detail(ui, t, &d.reports[i]);
    }

    fn detail(&mut self, ui: &mut Ui, t: &Skin, r: &Report) {
        t.card(ui, |ui| {
            ui.horizontal(|ui| { t.title(ui, &r.game); t.dim(ui, format!("{}, {}", r.when, time(r.secs))); });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 34.0;
                let hot = |v: Option<f32>, l: f32| if v.is_some_and(|v| v >= l) { HOT } else { t.text };
                stat(ui, t, "Average FPS", fps(r.fps), t.accent);
                stat(ui, t, "1% low", fps(r.low1), t.text);
                stat(ui, t, "0.1% low", fps(r.low01), t.text);
                stat(ui, t, "Frame time", if r.fps > 0.0 { format!("{:.1} ms", r.frame_ms) } else { "--".into() }, t.text);
                stat(ui, t, "Input delay", n(r.latency, " ms"), t.text);
                stat(ui, t, "Stutters", r.stutters.to_string(), t.text);
                stat(ui, t, "CPU max", n(r.cpu_temp_max, "°C"), hot(r.cpu_temp_max, self.cfg.cpu_alert));
                stat(ui, t, "GPU max", n(r.gpu_temp_max, "°C"), hot(r.gpu_temp_max, self.cfg.gpu_alert));
            });
        });
        t.card(ui, |ui| { ui.horizontal(|ui| { t.title(ui, "What holds it back:"); ui.label(RichText::new(&r.bottleneck).font(bold(16.0)).color(t.accent)); }); for a in &r.advice { ui.label(a); } });
        if r.fps > 0.0 && !r.benchmark { t.card(ui, |ui| { t.title(ui, "Stutters"); super::more::stutters(ui, t, &r.drops, r.secs, ""); }); }
        if r.series.len() > 1 {
            t.card(ui, |ui| { t.title(ui, "FPS"); chart(ui, t, 150.0, "", &[Line { name: "", col: t.accent, pts: r.series.iter().map(|s| (s.fps > 0.0).then_some(s.fps)).collect() }]); });
            let two = |f: fn(&crate::analysis::Sample) -> (Option<f32>, Option<f32>)| [Line { name: "CPU", col: t.accent, pts: r.series.iter().map(|s| f(s).0).collect() }, Line { name: "GPU", col: WARM, pts: r.series.iter().map(|s| f(s).1).collect() }];
            t.card(ui, |ui| { t.title(ui, "Temperature, °C"); chart(ui, t, 130.0, "°", &two(|s| (s.cpu_temp, s.gpu_temp))); });
            t.card(ui, |ui| { t.title(ui, "Usage, %"); chart(ui, t, 130.0, "%", &two(|s| (Some(s.cpu), s.gpu))); });
        }
        if ui.button("Delete this report").clicked() { self.cmd(Cmd::DeleteReport { id: r.id.clone() }); }
    }

    fn network(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        let w = &d.live.net;
        t.card(ui, |ui| {
            ui.label(RichText::new(if w.verdict.is_empty() { "Measuring" } else { &w.verdict }).font(bold(17.0)));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 40.0;
                stat(ui, t, "Ping", n(w.ping, " ms"), t.accent);
                stat(ui, t, "Jitter", format!("{:.1} ms", w.jitter), t.text);
                stat(ui, t, "Lost packets", format!("{:.0}%", w.loss), if w.loss > 2.0 { HOT } else { t.text });
                stat(ui, t, "To your router", n(w.router_ping, " ms"), t.text);
                if let Some(s) = w.signal { stat(ui, t, "Wi-Fi signal", format!("{s}%"), if s < 50 { WARM } else { t.text }); }
            });
            if !w.history.is_empty() { chart(ui, t, 130.0, " ms", &[Line { name: "", col: t.accent, pts: w.history.clone() }]); }
            if w.vpn { t.dim(ui, "A VPN is carrying your internet traffic."); }
            t.dim(ui, "Ping is measured to Cloudflare (1.1.1.1). Your game server may differ.");
        });
        t.section(ui, "Fixes", "", |ui| {
            ui.horizontal(|ui| { if ui.button("Clear DNS cache").clicked() { self.cmd(Cmd::FlushDns); } if ui.button("Reconnect Wi-Fi").clicked() { self.cmd(Cmd::ReconnectWifi); } t.dim(ui, "Reconnecting drops your connection for a few seconds."); });
        });
    }

    fn replays(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if t.primary(ui, "Save replay now").clicked() { self.cmd(Cmd::SaveReplay); }
            if ui.button("Open folder").clicked() { let _ = std::fs::create_dir_all(&self.cfg.clips_dir); let _ = win::shell_open(&self.cfg.clips_dir, "", false); }
            if ui.selectable_label(self.more, "Replay settings").clicked() { self.more = !self.more; }
            t.dim(ui, if d.live.replay == "Ready" { format!("Ready. Press {} to keep the last {} seconds.", self.cfg.key_replay, self.cfg.replay_secs) } else { "Records while gaming mode is on.".into() });
        });
        if self.more {
            self.recording(ui, t);
        }
        ui.add_space(12.0);
        if d.clips.is_empty() { t.dim(ui, "Saved clips appear here."); }
        let w = (ui.available_width() - 20.0) / 3.0;
        for row in d.clips.chunks(3).take(20) {
            ui.horizontal_top(|ui| for c in row {
                tile(ui, t, w, |ui| {
                    let size = vec2(ui.available_width(), ui.available_width() * 0.5625);
                    let play = match self.thumb(ui.ctx(), &c.path) { Some(x) => ui.add(Image::new(&x).fit_to_exact_size(size).corner_radius(t.radius.min(8)).sense(Sense::click())), None => ui.add_sized(size, Button::new("Play")) };
                    if play.on_hover_text("Play").clicked() { let _ = win::shell_open(&format!(r"{}\clip.mp4", c.path), "", false); }
                    ui.add(Label::new(RichText::new(&c.game).font(bold(14.5))).truncate());
                    t.dim(ui, format!("{}   {:.0} MB", c.when.replace('_', " "), c.mb));
                    ui.horizontal(|ui| {
                        if self.ask_delete.as_ref() == Some(&c.path) {
                            if ui.button(RichText::new("Move to Recycle Bin").color(HOT)).clicked() { self.cmd(Cmd::DeleteClip { path: c.path.clone() }); self.ask_delete = None; }
                            if ui.button("Keep").clicked() { self.ask_delete = None; }
                        } else {
                            if ui.button("Files").clicked() { let _ = win::shell_open(&c.path, "", false); }
                            if ui.button("Delete").clicked() { self.ask_delete = Some(c.path.clone()); }
                        }
                    });
                });
            });
        }
    }

    fn phone(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        self.permission(ui, t, d);
        t.section(ui, "Phone remote", "Start games, use the touchpad and save replays from your phone.", |ui| {
            let h = toggle(ui, t, &mut self.cfg.phone, "Phone control", "Works in your phone's browser on the same Wi-Fi.");
            self.changed(h);
            if !self.cfg.phone { return; }
            ui.horizontal(|ui| {
                match &d.phone_url {
                    Some(u) => {
                        if let Ok(q) = qrcode::QrCode::new(u.as_bytes()) {
                            let (m, k) = (q.width(), 5.0);
                            let (r, _) = ui.allocate_exact_size(Vec2::splat((m as f32 + 8.0) * k), Sense::hover());
                            ui.painter().rect_filled(r, 6, Color32::WHITE);
                            for (i, _) in q.to_colors().iter().enumerate().filter(|(_, c)| **c == qrcode::Color::Dark) {
                                ui.painter().rect_filled(Rect::from_min_size(r.min + vec2((i % m) as f32 + 4.0, (i / m) as f32 + 4.0) * k, Vec2::splat(k)), 0, Color32::BLACK);
                            }
                        }
                    }
                    None => t.dim(ui, "Finding this PC on your network"),
                }
                ui.vertical(|ui| {
                    t.title(ui, "Scan with your phone's camera");
                    t.dim(ui, "Then add the page to your home screen. Treat the code like a password: anyone on your Wi-Fi who has it can control this PC.");
                    ui.horizontal(|ui| {
                        if ui.button("Open over USB").clicked() { self.cmd(Cmd::Usb); }
                        if ui.button("Make a new code").clicked() { self.cmd(Cmd::NewPhoneCode); }
                    });
                    t.dim(ui, "USB needs USB debugging turned on in Android and adb on this PC.");
                });
            });
        });
        t.section(ui, "Shortcuts", "Buttons shown on the phone.", |ui| {
            let (mut gone, mut h) = (None, false);
            for (i, p) in self.cfg.pinned.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    h |= field(ui, TextEdit::singleline(&mut p.name).desired_width(140.0)).changed();
                    h |= field(ui, TextEdit::singleline(&mut p.target).desired_width(300.0)).changed();
                    if ui.button("Remove").clicked() { gone = Some(i); }
                });
            }
            if let Some(i) = gone { self.cfg.pinned.remove(i); h = true; }
            ui.horizontal(|ui| {
                field(ui, TextEdit::singleline(&mut self.url.0).hint_text("Name").desired_width(140.0));
                field(ui, TextEdit::singleline(&mut self.url.1).hint_text("Website, program path or link").desired_width(300.0));
                if ui.add_enabled(!self.url.0.trim().is_empty() && !self.url.1.trim().is_empty(), Button::new("Add")).clicked() {
                    let (n, u) = std::mem::take(&mut self.url);
                    self.cfg.pinned.push(Pinned { name: n.trim().into(), target: u.trim().trim_matches('"').into() });
                    h = true;
                }
            });
            self.changed(h);
        });
    }

    fn help(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        let has_key = !self.cfg.gemini_key.is_empty();
        let game = self.front(d).map(|g| g.name.clone());
        ui.add_space(6.0);
        ui.label(RichText::new(match &game { Some(g) => format!("Stuck in {}?", g.replace(['™', '®'], "")), None => "Stuck in a game?".into() }).font(bold(40.0)));
        let mut send = false;
        ui.horizontal(|ui| {
            let e = field(ui, TextEdit::singleline(&mut self.question).font(FontId::proportional(18.0)).margin(Margin::symmetric(14, 11)).hint_text("How do I beat the first boss?").desired_width((ui.available_width() - 330.0).max(300.0)));
            send |= e.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let q = format!("{} {}", game.as_deref().unwrap_or_default(), self.question.trim());
            let q = crate::core::encode(q.trim());
            let busy = self.asking.load(std::sync::atomic::Ordering::Relaxed);
            ui.add_enabled_ui(has_key && !busy, |ui| send |= t.primary(ui, if busy { "Thinking" } else { "Ask Gemini" }).clicked());
            if ui.button("ChatGPT").on_hover_text("Opens the free website with your question").clicked() { let _ = win::shell_open(&format!("https://chatgpt.com/?q={q}"), "", false); }
            if ui.button("YouTube").on_hover_text("Searches for a video").clicked() { let _ = win::shell_open(&format!("https://www.youtube.com/results?search_query={q}"), "", false); }
            send &= has_key && !busy && !self.question.trim().is_empty();
        });
        if send {
            let q = std::mem::take(&mut self.question).trim().to_string();
            self.chat.lock().unwrap().push((true, q.clone()));
            self.asking.store(true, std::sync::atomic::Ordering::Relaxed);
            let (chat, asking, ctx) = (self.chat.clone(), self.asking.clone(), ui.ctx().clone());
            std::thread::spawn(move || {
                let a = super::Api::ask(&q, game.as_deref()).unwrap_or_else(|e| e);
                chat.lock().unwrap().push((false, a));
                asking.store(false, std::sync::atomic::Ordering::Relaxed);
                ctx.request_repaint();
            });
        }
        // Newest first, so the answer appears right under the question box.
        let chat = self.chat.lock().unwrap().clone();
        for (mine, text) in chat.iter().rev().take(20) {
            if *mine { ui.label(RichText::new(text).font(bold(20.0)).color(t.accent)); ui.add_space(10.0); }
            else { ui.add_space(8.0); ui.add(Label::new(RichText::new(text).size(16.0)).wrap()); }
        }
        ui.add_space(6.0);
        if !has_key {
            t.section(ui, "Turn on Gemini", "Free, about two minutes. ChatGPT and YouTube work without it.", |ui| {
                ui.horizontal(|ui| { cell(ui, 24.0, RichText::new("1").font(bold(22.0)).color(t.accent)); if ui.button("Open Google AI Studio").clicked() { let _ = win::shell_open("https://aistudio.google.com/apikey", "", false); } ui.label("Sign in and press Create API key."); });
                ui.horizontal(|ui| {
                    cell(ui, 24.0, RichText::new("2").font(bold(22.0)).color(t.accent));
                    field(ui, TextEdit::singleline(&mut self.key).password(true).hint_text("Paste your key").desired_width(300.0));
                    if ui.add_enabled(!self.key.trim().is_empty(), Button::new("Save")).clicked() { let key = std::mem::take(&mut self.key); self.cmd(Cmd::SetKey { key }); }
                });
                t.dim(ui, "The key is stored encrypted on this PC. On the free plan, Google may use your questions and screenshots to improve its products.");
            });
        }
        t.section(ui, "While playing", "Help without leaving the game.", |ui| {
            ui.label(format!("Press {} and a small panel opens beside your game. Press it again to close.", self.cfg.key_help));
            if ui.button("Try the panel").clicked() { self.cmd(Cmd::Help); }
        });
        self.answers(ui, t);
    }

    /// Web pictures for one game. One click uses a picture.
    fn pick_art(&mut self, ui: &mut Ui, t: &Skin) {
        let Some(mut p) = self.picker.take() else { return };
        let ctx = ui.ctx().clone();
        for x in p.search.got.try_iter() { let h = ctx.load_texture(&x.url, x.small, TextureOptions::LINEAR); p.pics.push((h, x.url, x.name, x.from, x.fit)); }
        // Shown together and sorted, so pictures do not move under the pointer.
        let ready = p.search.ready();
        if !ready { ctx.request_repaint_after(std::time::Duration::from_millis(250)); }
        if ready && !p.sorted { p.sorted = true; p.pics.sort_by_key(|x| (3 - x.4.min(3), match x.3 { "Steam" => 0, "GOG" => 1, _ => 2 })); }
        let (mut keep, mut again) = (true, false);
        ui.horizontal(|ui| {
            if ui.button("Back").clicked() { keep = false; }
            ui.label(RichText::new(format!("Artwork for {}", p.game.name)).font(bold(28.0)));
        });
        ui.horizontal(|ui| {
            let e = field(ui, TextEdit::singleline(&mut p.words).hint_text("Game name").desired_width(300.0));
            again |= e.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            again |= t.primary(ui, "Search the web").clicked();
            ui.add_space(12.0);
            for (k, n) in [(Kind::Cover, "Cover"), (Kind::Hero, "Background")] { if ui.selectable_label(p.kind == k, n).clicked() && p.kind != k { p.kind = k; again = true; } }
            ui.add_space(12.0);
            if ui.button("Choose for me").on_hover_text("Drops the current pictures and finds them again").clicked() { self.art.refresh(&p.game); self.forget_hero(); self.say("Finding artwork"); keep = false; }
        });
        if again { p = Picker::with(&ctx, &p.game, p.kind, p.words); }
        t.dim(ui, if p.saving.is_some() { "Saving your choice".into() } else if p.failed { "That picture could not be downloaded. Try another one.".into() } else if !ready { "Searching Steam, GOG and Wikipedia".into() }
            else if p.pics.is_empty() { "Nothing found. Try the game's full name, or check your internet connection.".into() } else { format!("{} pictures. Click one to use it.", p.pics.len()) });
        ui.add_space(10.0);
        let wide = p.kind == Kind::Hero;
        let (gap, avail) = (16.0, ui.available_width());
        let cols = ((avail + gap) / (if wide { 300.0 } else { 160.0 } + gap)).floor().max(2.0);
        let w = (avail - gap * (cols - 1.0)) / cols;
        let h = if wide { w * 0.5625 } else { w * 1.5 };
        let mut hit = None;
        for row in p.pics.chunks(cols as usize).filter(|_| ready) {
            let (r, _) = ui.allocate_exact_size(vec2(avail, h + 46.0), Sense::hover());
            for (i, (x, url, name, from, _)) in row.iter().enumerate() {
                let q = Rect::from_min_size(r.min + vec2(i as f32 * (w + gap), 2.0), vec2(w, h));
                let resp = ui.interact(q, Id::unique(("pic", url)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Use picture: {name}, {from}")));
                own_mark(ui, &resp);
                let on = resp.hovered() || resp.has_focus();
                let s = x.resolution_vec2();
                let k = (w / s.x).max(h / s.y);
                Image::new(x).uv(Rect::from_center_size(pos2(0.5, 0.5), q.size() / (s * k))).corner_radius(t.radius.min(10)).paint_at(ui, q);
                let col = if on { t.accent } else { t.line };
                ui.painter().rect_stroke(q, t.radius.min(10), Stroke::new(if on { 3.0 } else { 1.0 }, col), StrokeKind::Inside);
                let text = Rect::from_min_size(q.left_bottom() + vec2(0.0, 4.0), vec2(w, 36.0));
                ui.scope_builder(UiBuilder::new().max_rect(text), |ui| { ui.spacing_mut().item_spacing.y = 0.0; ui.add(Label::new(RichText::new(name).size(13.5)).truncate()); ui.label(RichText::new(*from).size(12.0).color(t.dim)); });
                if resp.clicked() { hit = Some(url.clone()); }
            }
        }
        if let Some(u) = hit && p.saving.is_none() { p.failed = false; p.saving = Some(self.art.choose(&ctx, &p.game, p.kind, u)); }
        match p.saving.as_ref().map(|s| s.try_recv()) {
            Some(Ok(true)) => { if wide { self.forget_hero(); } self.say("Artwork saved"); keep = false; }
            Some(Ok(false)) | Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => { p.saving = None; p.failed = true; }
            _ => {}
        }
        if keep { self.picker = Some(p); }
    }

    fn recording(&mut self, ui: &mut Ui, t: &Skin) {
        let mut hit = false;
        let c = &mut self.cfg;
        t.section(ui, "Recording", "Only the last moments are kept, in memory, until you save.", |ui| {
            hit |= toggle(ui, t, &mut c.replay, "Instant replay during gaming mode", "");
            hit |= toggle(ui, t, &mut c.replay_mic, "Record my microphone", "Saved as its own file, mic.wav, next to game.wav and clip.mp4.");
            ui.horizontal(|ui| { cell(ui, 130.0, "Length"); hit |= ui.add(Slider::new(&mut c.replay_secs, 10..=120).suffix(" s")).changed(); });
            hit |= choice(ui, "Frame rate", &mut c.replay_fps, &[(30, "30"), (60, "60"), (120, "120")]);
            hit |= choice(ui, "Quality", &mut c.replay_quality, &[(28, "Small files"), (24, "Balanced"), (20, "Best")]);
            ui.horizontal(|ui| { cell(ui, 130.0, "Folder"); hit |= field(ui, TextEdit::singleline(&mut c.clips_dir).desired_width(380.0)).changed(); });
        });
        self.changed(hit);
    }
    /// The Gemini models this key may use. Asked for once, when the list is first shown.
    fn gemini_models(&mut self, ui: &mut Ui, t: &Skin) -> bool {
        if !self.models.asked {
            self.models.asked = true;
            let (cfg, to, ctx) = (self.cfg.clone(), self.models.list.clone(), ui.ctx().clone());
            std::thread::spawn(move || { *to.lock().unwrap() = Some(crate::assistant::models(&cfg)); ctx.request_repaint(); });
        }
        let got = self.models.list.lock().unwrap().clone();
        let mut list = got.clone().and_then(Result::ok).filter(|l| !l.is_empty()).unwrap_or_else(|| crate::assistant::COMMON.iter().map(|m| (m.0.to_string(), m.1.to_string())).collect());
        let now = self.cfg.gemini_model.clone();
        if !list.iter().any(|m| m.0 == now) { list.insert(0, (now.clone(), now.clone())); }
        let mut hit = false;
        ui.horizontal(|ui| {
            cell(ui, 130.0, "Gemini model");
            let title = list.iter().find(|m| m.0 == now).map_or(now.clone(), |m| m.1.clone());
            ComboBox::from_id_salt("gemini").width(300.0).height(420.0).selected_text(title).show_ui(ui, |ui| for (id, n) in &list { hit |= ui.selectable_value(&mut self.cfg.gemini_model, id.clone(), n).on_hover_text(id).changed(); });
            if ui.button("Remove my key").clicked() { self.cmd(Cmd::SetKey { key: String::new() }); }
        });
        t.dim(ui, match got { None => "Fetching the list from Google".to_string(), Some(Err(e)) => format!("The full list could not be fetched. {e}"), Some(Ok(_)) => "Flash answers fast and has the largest free limit. Pro thinks longer and may need a paid key. If a model is busy, Vanta tries another.".into() });
        hit
    }
    fn answers(&mut self, ui: &mut Ui, t: &Skin) {
        t.section(ui, "AI answers", "", |ui| {
            let on = self.cfg.hints_only;
            let mut h = toggle(ui, t, &mut self.cfg.hints_only, "Hints only", if on { "When you are stuck and ask Gemini, it gives a small nudge, such as \"look behind the waterfall\", and keeps the solution to itself." } else { "Off: when you are stuck and ask Gemini, it tells you the solution step by step. On: only a small nudge." });
            h |= toggle(ui, t, &mut self.cfg.send_screenshot, "Offer a screenshot in the panel", "You can untick it before sending.");
            if !self.cfg.gemini_key.is_empty() {
                h |= self.gemini_models(ui, t);
            }
            self.changed(h);
        });
    }

    // ---- Settings -----------------------------------------------------------
    fn general(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        self.permission(ui, t, d);
        let mut h = false;
        let c = &mut self.cfg;
        t.section(ui, "Starting and closing", "", |ui| {
            h |= toggle(ui, t, &mut c.autostart, "Start Vanta with Windows", "Waits quietly in the tray.");
            h |= toggle(ui, t, &mut c.auto_detect, "Turn gaming mode on when a game starts", "");
            h |= toggle(ui, t, &mut c.quit_on_close, "Quit when I close the window", "Off: Vanta stays in the tray and keeps noticing games.");
        });
        t.section(ui, "Home", "", |ui| {
            h |= choice(ui, "Game picture", &mut c.backdrop, BACKDROPS);
            h |= toggle(ui, t, &mut c.home_numbers, "Show live numbers", "CPU, GPU, memory and ping along the bottom.");
        });
        t.section(ui, "Messages", "", |ui| {
            h |= toggle(ui, t, &mut c.notices, "Show messages", "In Vanta's corner, and over the game when a replay is saved.");
        });
        self.changed(h);
        t.section(ui, "Your data", "Settings, reports and artwork are kept on this PC.", |ui| ui.horizontal(|ui| {
            if ui.button("Open Vanta's folder").clicked() { let _ = win::shell_open(&crate::config::data_dir().to_string_lossy(), "", false); }
            if self.ask_reset {
                if ui.button(RichText::new("Reset settings now").color(HOT)).clicked() { self.cfg = self.cfg.reset(); self.changed(true); self.ask_reset = false; self.say("Settings are back to normal. Your games and chosen apps were kept."); }
                if ui.button("Cancel").clicked() { self.ask_reset = false; }
            } else if ui.button("Reset settings").on_hover_text("Keeps your games, chosen apps, phone code and AI key").clicked() { self.ask_reset = true; }
        }));
        t.section(ui, "Updates", concat!("This is version ", env!("CARGO_PKG_VERSION_MAJOR"), "."), |ui| {
            let u = &d.live.update;
            if let Some(k) = u.progress {
                ui.label(if u.note.is_empty() { format!("Downloading Vanta {}, {:.0}%", u.version, k * 100.0) } else { u.note.clone() });
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().min(420.0), 6.0), Sense::hover());
                ui.painter().rect_filled(r, 3, t.line);
                ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(r.width() * k, r.height())), 3, t.accent);
                return;
            }
            if u.version > 0 { ui.label(RichText::new(format!("Vanta {} is ready", u.version)).font(bold(18.0))); }
            if !u.note.is_empty() { t.dim(ui, u.note.as_str()); }
            ui.horizontal(|ui| {
                if u.version > 0 {
                    if t.primary(ui, "Update now").on_hover_text(format!("{} MB. Vanta closes and opens again by itself. Your settings stay.", u.mb)).clicked() { self.cmd(Cmd::Update); }
                    if ui.button("What is new").clicked() { std::thread::spawn(|| win::shell_open(crate::update::PAGE, "", false)); }
                } else if ui.button("Look for updates").clicked() { self.cmd(Cmd::UpdateCheck); }
            });
            if toggle(ui, t, &mut self.cfg.updates, "Look once a day", "Asks GitHub for the newest version number. Nothing about you is sent.") { self.changed(true); }
        });
        t.section(ui, "Vanta", "", |ui| {
            if crate::install::here() { t.dim(ui, "Installed on this PC. Remove it in Windows Settings, Apps."); }
            else if t.primary(ui, "Install on this PC").on_hover_text("Adds Vanta to the Start menu. It closes and opens again.").clicked() { super::spawn_self("--install"); }
            if ui.button("Quit Vanta completely").clicked() { let _ = self.tx.send(super::Post::Cmd(Cmd::Quit)); }
        });
    }
    fn look_settings(&mut self, ui: &mut Ui, t: &Skin) {
        let mut h = false;
        let c = &mut self.cfg;
        t.section(ui, "Colours", "", |ui| {
            h |= choice(ui, "Theme", &mut c.theme, &[(ThemeKind::Minimal, "Minimal"), (ThemeKind::Neon, "Neon"), (ThemeKind::Glass, "Glass")]);
            ui.horizontal(|ui| {
                cell(ui, 130.0, "Accent colour");
                for a in [[0, 229, 255], [255, 64, 160], [124, 255, 107], [255, 159, 67], [150, 130, 255], [240, 241, 244]] {
                    let (r, resp) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
                    ui.painter().circle(r.center(), 10.0, Color32::from_rgb(a[0], a[1], a[2]), Stroke::new(if c.accent == a { 2.5 } else { 0.0 }, t.text));
                    if resp.clicked() { c.accent = a; h = true; }
                }
                h |= ui.color_edit_button_srgb(&mut c.accent).changed();
            });
        });
        t.section(ui, "Font", "Mix uses all four: each where it reads best.", |ui| h |= choice(ui, "Text style", &mut c.font, &[(FontKind::Mix, "Mix"), (FontKind::Segoe, "Segoe UI"), (FontKind::Outfit, "Outfit"), (FontKind::Sora, "Sora"), (FontKind::Grotesk, "Space Grotesk")]));
        t.section(ui, "Size", "", |ui| h |= choice(ui, "Text and buttons", &mut c.ui_scale, &[(0.9, "Small"), (1.0, "Normal"), (1.1, "Large"), (1.25, "Extra large")]));
        t.section(ui, "Game background", "The wide picture of your last game.", |ui| {
            h |= choice(ui, "Show it", &mut c.backdrop, BACKDROPS);
            if c.backdrop != Backdrop::Off { ui.horizontal(|ui| { cell(ui, 130.0, "Brightness"); h |= ui.add(Slider::new(&mut c.backdrop_strength, 0.1..=1.0).fixed_decimals(1)).changed(); }); }
        });
        t.section(ui, "Turning on and off", "", |ui| {
            h |= toggle(ui, t, &mut c.sound, "Sound", "Plays when gaming mode turns on or off.");
            if c.sound { ui.horizontal(|ui| {
                cell(ui, 130.0, "Volume");
                let mut v = c.volume * 100.0;
                let e = ui.add(Slider::new(&mut v, 10.0..=100.0).step_by(10.0).suffix(" %"));
                if e.changed() { c.volume = v / 100.0; h = true; }
                if ui.button("Listen").clicked() { crate::sound::play(crate::sound::Kind::Hit, c.volume); }
            }); }
            h |= toggle(ui, t, &mut c.motion, "Animation", "Turn off for a calmer screen.");
        });
        self.changed(h);
    }
    fn record_settings(&mut self, ui: &mut Ui, t: &Skin) {
        self.recording(ui, t);
        let mut h = false;
        t.section(ui, "Reports and benchmark", "", |ui| {
            h |= toggle(ui, t, &mut self.cfg.save_reports, "Save a report after each game", "FPS, heat and what slowed the game. For sessions over a minute.");
            ui.horizontal(|ui| { cell(ui, 130.0, "Benchmark length"); h |= ui.add(Slider::new(&mut self.cfg.bench_secs, 10..=300).suffix(" s")).changed(); });
        });
        self.changed(h);
    }
    fn game_settings(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        t.section(ui, "Artwork", "Only the game's name is sent.", |ui| {
            if toggle(ui, t, &mut self.cfg.art_web, "Get missing artwork and game info from the web", "From Epic, Steam, GOG and Wikipedia.") { self.art.web.store(self.cfg.art_web, std::sync::atomic::Ordering::Relaxed); if self.cfg.art_web { self.art.retry(); } self.changed(true); }
            ui.horizontal(|ui| {
                if ui.button("Look for missing artwork").clicked() { self.art.retry(); self.infos.retry(); self.say("Looking for missing artwork"); }
                if ui.button("Download all artwork again").on_hover_text("Pictures you picked stay").clicked() { self.art.refresh_all(); self.forget_hero(); self.say("Downloading artwork again"); }
            });
            t.dim(ui, "To pick a picture yourself, open a game and choose Options.");
        });
        t.section(ui, "Library", "Steam, Epic, EA and GOG are found automatically.", |ui| {
            t.dim(ui, format!("{} games, {} added by you.", d.games.len(), self.cfg.manual_games.len()));
            ui.horizontal(|ui| { if ui.button("Find new games").clicked() { self.launchers = crate::library::launchers(); self.cmd(Cmd::Rescan); } if ui.button("Open Games").clicked() { self.page = Page::Library; } });
        });
        let mut h = false;
        t.section(ui, "Save backups", "Copies of your saved games.", |ui| {
            h |= toggle(ui, t, &mut self.cfg.save_backup, "Copy saves when a game closes", "Only on this PC. Each game's page shows its copies and puts them back.");
            if self.cfg.save_backup { ui.horizontal(|ui| { cell(ui, 130.0, "Copies per game"); h |= ui.add(Slider::new(&mut self.cfg.save_copies, 1..=20)).changed(); }); }
        });
        self.changed(h);
        t.section(ui, "Epic Games", "Play time of your Epic games.", |ui| self.epic_account(ui, t));
        t.section(ui, "Steam prices", "Shown on the page of a game.", |ui| {
            ui.horizontal(|ui| {
                cell(ui, 130.0, "Country");
                let mut c = self.cfg.price_region.clone();
                let hint = Config { price_region: String::new(), ..self.cfg.clone() }.region();
                if field(ui, TextEdit::singleline(&mut c).char_limit(2).hint_text(hint).desired_width(60.0)).changed() { self.cfg.price_region = c.to_uppercase(); if c.len() != 1 { self.infos.forget(); } self.changed(true); }
                t.dim(ui, "Two letters, such as US, GB or BD.");
            });
        });
        let mut h = false;
        t.section(ui, "Anti-cheat", "Automatic covers Fortnite, FC 26 and other known games.", |ui| h |= choice(ui, "Mode", &mut self.cfg.anti_cheat, &[(AntiCheat::Auto, "Automatic"), (AntiCheat::On, "Always on"), (AntiCheat::Off, "Off")]));
        self.changed(h);
    }
    fn hotkeys(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        let mut h = false;
        t.section(ui, "Hotkeys", "They work inside games. Click one, then press the new keys.", |ui| {
            // Listen first, so the click that starts recording is not part of it.
            if let Some(i) = self.rec {
                ui.ctx().request_repaint();
                match ui.input(|i| i.events.iter().find_map(|e| match e { Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)), _ => None })) {
                    Some((Key::Escape, _)) => self.rec = None,
                    Some((k, m)) => if let Some(s) = combo(k, m) { *self.key_mut(i) = s; self.rec = None; h = true; },
                    None => {}
                }
            }
            let all: Vec<String> = (0..KEYS.len()).map(|i| self.key_mut(i).clone()).collect();
            for (i, (n, help)) in KEYS.iter().copied().enumerate() {
                if i == 6 { t.dim(ui, "The next three belong to the card over the game and are Vanta's only while the card offers them."); }
                ui.horizontal(|ui| {
                    cell(ui, 170.0, n).on_hover_text(help);
                    let on = self.rec == Some(i);
                    let s = if on { "Press the keys" } else if all[i].is_empty() { "Off" } else { &all[i] };
                    if ui.add_sized([170.0, 32.0], Button::new(RichText::new(s).font(bold(17.0))).selected(on)).clicked() { self.rec = if on { None } else { Some(i) }; }
                    if !all[i].is_empty() && ui.button("Turn off").clicked() { self.key_mut(i).clear(); self.rec = None; h = true; }
                    if all.iter().filter(|k| **k == all[i] && !k.is_empty()).count() > 1 { ui.label(RichText::new("Used twice here").color(WARM)); }
                    else if d.live.taken.contains(&all[i]) { ui.label(RichText::new("Another program uses these keys").color(WARM)); }
                });
            }
            if ui.button("Use the standard keys").clicked() { let c = Config::default(); let k = &mut self.cfg; (k.key_overlay, k.key_replay, k.key_help, k.key_bench, k.key_tune, k.key_learn, k.key_apply, k.key_back, k.key_hide) = (c.key_overlay, c.key_replay, c.key_help, c.key_bench, c.key_tune, c.key_learn, c.key_apply, c.key_back, c.key_hide); h = true; }
            t.dim(ui, "Use Ctrl, Alt or Shift with a letter, a number or F1 to F12. If another program holds a standard key, Vanta moves to a free one by itself.");
        });
        t.section(ui, "Controller", "Xbox controllers and others that Windows treats as one.", |ui| {
            h |= toggle(ui, t, &mut self.cfg.pad, "Use Vanta with a controller", "Only while Vanta's window is in front, so it never gets in the way of a game.");
            if !self.cfg.pad { return; }
            if choice(ui, "Vibration", &mut self.cfg.rumble, &[(0.0, "Off"), (0.4, "Soft"), (0.7, "Normal"), (1.0, "Strong")]) { h = true; crate::pad::buzz(crate::pad::Buzz::On, self.cfg.rumble); }
            t.dim(ui, "You feel it when gaming mode turns on or off, when a replay is saved, and as small ticks while you move around in Vanta.");
        });
        self.changed(h);
    }
    fn key_mut(&mut self, i: usize) -> &mut String { let c = &mut self.cfg; match i { 0 => &mut c.key_overlay, 1 => &mut c.key_replay, 2 => &mut c.key_help, 3 => &mut c.key_bench, 4 => &mut c.key_tune, 5 => &mut c.key_learn, 6 => &mut c.key_apply, 7 => &mut c.key_back, _ => &mut c.key_hide } }
    fn more_settings(&mut self, ui: &mut Ui, t: &Skin) {
        let mut h = false;
        t.section(ui, "Phone remote", "Control this PC from your phone's browser.", |ui| {
            h |= toggle(ui, t, &mut self.cfg.phone, "Phone control", "Works on the same Wi-Fi.");
            if ui.button("Show the code and shortcuts").clicked() { self.page = Page::Phone; }
        });
        self.changed(h);
        self.answers(ui, t);
    }
}

const BACKDROPS: &[(Backdrop, &str)] = &[(Backdrop::Off, "Off"), (Backdrop::Home, "On Home"), (Backdrop::All, "Everywhere")];

/// Keys pressed, as text such as "Ctrl+Alt+F9". Letters and numbers need Ctrl or Alt.
/// The order `key_mut` counts in.
const KEYS: [(&str, &str); 9] = [("Overlay", "Shows or hides the FPS overlay"), ("Save replay", "Saves the last seconds"), ("AI help", "Opens the panel beside the game"), ("Benchmark", "Starts or stops a benchmark"), ("Tune the game", "Measures the game, then goes on to the next step"),
    ("Learn costs", "Starts the test that measures what each setting costs. During the test it passes over a setting"), ("Set list and restart", "Vanta writes the list into the game's settings file and starts the game again"), ("Old settings back", "After a slower result"), ("Hide the card", "Hides the card over the game")];
fn combo(k: Key, m: Modifiers) -> Option<String> {
    let n = k.name();
    let f = n.strip_prefix('F').and_then(|x| x.parse::<u32>().ok()).is_some_and(|x| (1..=24).contains(&x));
    if !(f || n.len() == 1 && n.as_bytes()[0].is_ascii_alphanumeric() && (m.ctrl || m.alt)) { return None; }
    Some([(m.ctrl, "Ctrl+"), (m.alt, "Alt+"), (m.shift, "Shift+")].iter().filter(|x| x.0).map(|x| x.1).collect::<String>() + n)
}

/// What the next chosen program file is for.
#[derive(Clone, Copy, PartialEq)]
pub enum PickFor { Game, Launcher, Start, Past }
#[derive(Clone, Copy, PartialEq)]
pub enum Sort { Recent, Most, Name }

/// One line of text, cut off where the room ends. `at` is its left end, halfway up.
/// Gap, number and width of the columns on the Games pages.
fn grid(ui: &Ui) -> (f32, usize, f32) {
    let (gap, avail) = (18.0, ui.available_width());
    let cols = ((avail + gap) / (164.0 + gap)).floor().max(2.0);
    (gap, cols as usize, (avail - gap * (cols - 1.0)) / cols)
}
fn badge(ui: &Ui, t: &Skin, at: Pos2, s: &str) {
    let g = ui.painter().layout_no_wrap(s.into(), bold(13.0), t.accent);
    ui.painter().rect_filled(Rect::from_min_size(at, g.size() + vec2(12.0, 6.0)), t.radius.min(6), Color32::from_black_alpha(190));
    ui.painter().galley(at + vec2(6.0, 3.0), g, t.accent);
}
fn short(s: &str, n: usize) -> String { if s.chars().count() <= n { s.into() } else { s.chars().take(n - 1).collect::<String>().trim_end().to_string() + "…" } }
/// "Yesterday" inside a sentence.
pub trait Lower { fn to_lowercase_first(&self) -> String; }
impl Lower for String { fn to_lowercase_first(&self) -> String { if self.starts_with(['T', 'Y', 'N']) { self.to_lowercase() } else { self.clone() } } }
pub fn line(ui: &Ui, s: &str, font: FontId, col: Color32, at: Pos2, room: f32) {
    let mut job = text::LayoutJob::simple(s.into(), font, col, room);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let g = ui.painter().layout_job(job);
    ui.painter().galley(pos2(at.x, at.y - g.size().y / 2.0), g, col);
}

/// Choosing a web picture for one game.
pub struct Picker { game: Game, kind: Kind, words: String, search: art::Search, pics: Vec<(TextureHandle, String, String, &'static str, u8)>, sorted: bool, saving: Option<std::sync::mpsc::Receiver<bool>>, failed: bool }
impl Picker {
    pub fn new(ctx: &Context, g: &Game, kind: Kind) -> Self { let words = art::plain(&g.name); Self::with(ctx, g, kind, words) }
    fn with(ctx: &Context, g: &Game, kind: Kind, words: String) -> Self { Self { game: g.clone(), kind, search: art::search(ctx, &words, kind), words, pics: vec![], sorted: false, saving: None, failed: false } }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pressed_keys_become_hotkeys() {
        let (alt, none) = (Modifiers::ALT, Modifiers::NONE);
        assert_eq!(combo(Key::F9, alt).as_deref(), Some("Alt+F9"));
        assert_eq!(combo(Key::Num5, Modifiers { ctrl: true, shift: true, ..none }).as_deref(), Some("Ctrl+Shift+5"));
        assert_eq!((combo(Key::A, none), combo(Key::Enter, alt)), (None, None));
        for k in ["Alt+F9", "Ctrl+Shift+5", "Ctrl+Alt+K"] { assert!(win::parse_hotkey(k).is_some()); }
    }
}
