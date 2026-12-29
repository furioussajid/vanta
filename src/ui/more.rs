//! The lower part of a game's page: FPS over time, saved graphics setups and copies of its saves.
use super::{App, Data, look::*, storage::size_text};
use crate::{config::{AntiCheat, Config}, core::Cmd, history::{date_text, day_text}, hitch, known::{self, Ready, Setup}, library::Game, saves::{self, Copy}, sensors, trend::{self, Point}, tune::{self, Goal, Profile, Shot}, win};
use egui::*;
use std::{path::PathBuf, sync::{Arc, Mutex}, thread, time::{Duration, Instant}};

impl Found {
    /// The game's file holds exactly this setup.
    fn uses(&self, k: &Pick) -> bool {
        let here = |at: Vec<usize>| self.profile.as_ref().is_some_and(|p| p.ladders.iter().zip(at).all(|(l, a)| l.at == a));
        match k { Pick::Goal(g) => self.profile.as_ref().zip(self.ready.iter().find(|r| r.goal == *g)).is_some_and(|(p, r)| here(known::places(p, &r.at))), Pick::Ai => self.used.iter().any(|u| u == known::AI), Pick::Saved(n) => self.used.contains(n), Pick::Own => false }
    }
}
/// What is read from the disk for one game, away from the drawing.
#[derive(Clone, Default)]
struct Found { setups: Vec<Setup>, /// The settings file. None: Vanta does not know it or leaves it alone.
    profile: Option<Arc<Profile>>, /// A measured session: speed, places of its settings, and when.
    base: Option<(Shot, Vec<usize>, i64)>, scale: f32, hz: f32, ready: Vec<Ready>, /// Setups whose values the file holds, and whether a test would improve the AI preset.
    used: Vec<String>, on_ai: bool, warn: Option<String>, /// Vanta may not write to the file, or the game has protection.
    stop: bool, protected: bool, saves: Option<PathBuf>, copies: Vec<Copy>, points: Vec<Point> }
#[derive(Default)]
pub struct Shown { id: String, looked: Option<Instant>, busy: Arc<Mutex<bool>>, found: Arc<Mutex<Option<Found>>>, name: String, dir: Option<String>, ask: Option<String>,
    /// The chosen setup, the places it shows, and the typed goal.
    pick: Pick, at: Option<Vec<usize>>, fps: String,
    /// A question to the AI is on its way: its text, when it was asked, and whether Vanta has begun on it.
    wish: String, asked: bool, since: i64, seen: bool, ended: Option<Instant>,
    /// What the AI aims for, whether missing setups were asked for, and the age of the setup that is shown.
    aim: Goal, filled: bool, /// The setup in use was chosen when the page opened.
    chosen: bool, from: i64, /// Height of the list, kept free while the AI works, so the page does not jump.
    tall: f32 }
#[derive(Clone, PartialEq)]
enum Pick { Goal(Goal), Ai, Own, Saved(String) }
impl Default for Pick { fn default() -> Self { Self::Goal(Goal::Screen) } }

fn look(g: &Game, cfg: &Config, protected: bool) -> Found {
    let exe = known::get(&g.id).map(|k| k.exe).filter(|e| !e.is_empty()).unwrap_or(g.exe.clone());
    let p = if cfg.anti_cheat == AntiCheat::On { None } else { tune::profile(&exe, sensors::card().0.contains("RTX")).filter(|p| p.safe || !protected).map(|p| known::fit(&g.id, p)) };
    let setups = known::setups(&g.id);
    let check = p.as_ref().map(|p| known::state(&g.id, p)).unwrap_or_default();
    Found {
        used: p.as_ref().map(|p| setups.iter().filter(|s| !s.values.is_empty() && s.changes(p).is_empty()).map(|s| s.name.clone()).collect()).unwrap_or_default(),
        on_ai: p.as_ref().is_some_and(|p| known::on_ai(&g.id, p)),
        warn: check.text(), stop: check.stop, protected, base: p.as_ref().and_then(|p| known::base(g, p).map(|b| (b.shot, b.places(p), b.when))), scale: known::scale(&g.id).unwrap_or(1.0), hz: win::screen_hz(0), ready: known::get(&g.id).map(|k| k.ready).unwrap_or_default(), profile: p.map(Arc::new), setups,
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
        if self.looked.is_none_or(|a| a.elapsed() > Duration::from_secs(4)) && !*self.busy.lock().unwrap() {
            self.looked = Some(Instant::now());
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
    fn again(&mut self) { self.looked = Some(Instant::now() - Duration::from_millis(3200)); }
}

impl App {
    pub fn more_about(&mut self, ui: &mut Ui, t: &Skin, d: &Data, g: &Game) {
        let mut s = std::mem::take(&mut self.shown);
        if let Some(f) = s.refresh(ui.ctx(), g, &self.cfg) {
            self.speed(ui, t, d, g, &f.points);
            self.setups(ui, t, d, g, &f, &mut s);
            self.compare(ui, t, &g.id, d.live.tune.rev);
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

    /// Ready-made, AI and saved setups in one menu. Each is stored for itself, so using one never changes another.
    fn setups(&mut self, ui: &mut Ui, t: &Skin, d: &Data, g: &Game, f: &Found, s: &mut Shown) {
        let asking = d.live.asking == g.id;
        if s.asked {
            if asking { s.ended = None; s.seen = true; }
            else if f.setups.iter().any(|x| x.name == known::AI && x.when >= s.since) { s.asked = false; if s.pick == Pick::Ai { s.at = None; } }
            else if s.seen || s.since + 8 < crate::history::now() { if s.ended.get_or_insert_with(Instant::now).elapsed().as_secs() > 4 { s.asked = false; } }
        }
        // Setups that are missing are worked out once, by the part of Vanta that keeps them.
        if f.profile.is_some() && f.ready.len() < 3 && !s.filled { s.filled = true; self.cmd(Cmd::SetupFill { id: g.id.clone() }); s.again(); }
        // The page opens with the setup that is in use.
        if !std::mem::replace(&mut s.chosen, true) && f.on_ai { s.pick = Pick::Ai; }
        let playing = d.live.game.as_ref() == Some(&g.name);
        let cap = f.profile.as_ref().and_then(|p| p.cap);
        let title = |k: &Pick| match k {
            Pick::Goal(Goal::Screen) => format!("Match my screen, {:.0} FPS", Goal::Screen.fps(f.hz, cap)), Pick::Goal(Goal::Speed) => "Highest FPS, lowest delay".into(), Pick::Goal(Goal::Looks) => "Best picture, still playable".into(),
            Pick::Ai => known::AI.to_string(), Pick::Own => "Custom".into(), Pick::Saved(n) => n.clone(),
        };
        let help = if f.profile.is_some() { "Pick one, look at its values, then press Use." } else { "Vanta does not write to this game's settings. The AI can still list the best values for its menu." };
        t.section(ui, "Graphics setups", help, |ui| {
            if let Some(w) = &f.warn { ui.label(RichText::new(w).color(WARM)); }
            if f.profile.is_none() { s.pick = Pick::Ai; }
            if let Pick::Saved(n) = &s.pick && !f.setups.iter().any(|x| x.name == *n) { (s.pick, s.at) = (Pick::Goal(Goal::Screen), None); }
            let before = s.pick.clone();
            ui.horizontal(|ui| {
                ComboBox::from_id_salt("setup").width(290.0).height(460.0).selected_text(title(&s.pick)).show_ui(ui, |ui| {
                    let all = [Pick::Goal(Goal::Screen), Pick::Goal(Goal::Speed), Pick::Goal(Goal::Looks), Pick::Ai, Pick::Own];
                    let mine: Vec<Pick> = f.setups.iter().filter(|x| x.name != known::AI).map(|x| Pick::Saved(x.name.clone())).collect();
                    for k in all.into_iter().filter(|k| f.profile.is_some() || *k == Pick::Ai) { let n = format!("{}{}", title(&k), if f.uses(&k) { "  (in use)" } else { "" }); ui.selectable_value(&mut s.pick, k, n); }
                    if !mine.is_empty() { ui.separator(); }
                    for k in mine { let n = format!("{}{}", title(&k), if f.uses(&k) { "  (in use)" } else { "" }); ui.selectable_value(&mut s.pick, k, n); }
                });
                if s.pick == Pick::Own && f.base.is_some() {
                    let e = field(ui, TextEdit::singleline(&mut s.fps).hint_text(format!("{:.0}", f.hz)).char_limit(3).desired_width(46.0));
                    t.dim(ui, "FPS");
                    // Typed: the list below is worked out anew for this speed.
                    if e.changed() { s.at = None; }
                }
                if let Pick::Saved(n) = s.pick.clone() {
                    if s.ask.as_ref() == Some(&n) {
                        if ui.button(RichText::new("Delete").color(HOT)).clicked() { self.cmd(Cmd::SetupDelete { id: g.id.clone(), name: n }); s.ask = None; s.again(); }
                        if ui.button("Keep").clicked() { s.ask = None; }
                    } else if cross(ui, t, &format!("Delete {n}")).clicked() { s.ask = Some(n); }
                }
                if ui.add_enabled(d.live.asking.is_empty() && !s.asked, Button::new(RichText::new(if asking || s.asked { "Asking Gemini" } else { "Ask AI" }).font(bold(16.0)).color(t.accent))).on_hover_text("Reads player guides and asks Gemini for the best settings on this PC. The answer becomes the AI preset. Nothing in the game changes until you press Use.").clicked() {
                    if self.cfg.gemini_key.is_empty() { self.say("Add your free Gemini key on the AI help page first."); } else {
                        // Speed or looks, if that was chosen. Otherwise the screen's speed.
                        if let Pick::Goal(k) = s.pick { s.aim = k; }
                        self.cmd(Cmd::SetupAsk { id: g.id.clone(), goal: Some(s.aim), fps: s.aim.fps(f.hz, cap), wish: s.wish.trim().into() });
                        (s.asked, s.seen, s.ended, s.since, s.pick) = (true, false, None, crate::history::now(), Pick::Ai);
                    }
                }
            });
            // Custom starts from the list that was shown.
            if s.pick != before { if s.pick != Pick::Own { s.at = None; } s.ask = None; }
            if s.pick == Pick::Ai { self.ai_part(ui, t, d, g, f, s, asking); }
            let top = ui.cursor().top();
            if let Some(p) = &f.profile && !(s.pick == Pick::Ai && (asking || s.asked)) { self.values(ui, t, g, f, s, p, playing, d.live.tune.stage.busy()); s.tall = ui.cursor().top() - top; }
            if let Some(x) = f.setups.iter().find(|x| s.pick == Pick::Ai && x.name == known::AI) { advice(ui, t, x); }
        });
        // Without this a finished answer would wait for the next look at the disk.
        if s.asked { ui.ctx().request_repaint_after(Duration::from_millis(500)); if !asking && s.looked.is_some_and(|l| l.elapsed().as_secs_f32() > 1.0) { s.looked = None; } }
    }

    #[allow(clippy::too_many_arguments)]
    fn ai_part(&mut self, ui: &mut Ui, t: &Skin, d: &Data, g: &Game, f: &Found, s: &mut Shown, asking: bool) {
        let have = f.setups.iter().find(|x| x.name == known::AI);
        if asking || s.asked { ui.horizontal(|ui| { ui.spinner(); ui.label("Gemini is choosing the settings. This can take a minute."); }); ui.add_space((s.tall - 40.0).max(0.0)); return; }
        if d.live.ask_game == g.id && !d.live.ask_error.is_empty() { ui.label(RichText::new(format!("Gemini gave no list. {}", d.live.ask_error)).color(WARM)); }
        match have {
            Some(x) => {
                let at = |v: i64| format!("{}, {}", day_text(v).to_lowercase(), crate::history::clock_text(v));
                t.dim(ui, format!("Made {}, for {:.0} FPS. Asking again replaces it.", at(x.when), x.fps));
                if x.tested > 0 { ui.label(RichText::new(match &x.shot { Some(s) => format!("Improved by the test in the game {}: {:.0} FPS, 1% low {:.0}.", at(x.tested), s.fps, s.low1), None => format!("Improved by the test in the game {}. Measure again to confirm it.", at(x.tested)) }).color(t.accent)); }
            }
            None => t.dim(ui, "Press Ask AI, and Gemini fills this preset with the best settings for this game on your PC. You need not write anything."),
        }
        field(ui, TextEdit::singleline(&mut s.wish).hint_text("A wish for the AI, if you have one").char_limit(200).desired_width(370.0));
    }

    #[allow(clippy::too_many_arguments)]
    fn values(&mut self, ui: &mut Ui, t: &Skin, g: &Game, f: &Found, s: &mut Shown, p: &Profile, playing: bool, busy: bool) {
        let l = &p.ladders;
        let known = f.base.as_ref().map(|b| (&b.0, b.1.as_slice()));
        let saved = match &s.pick { Pick::Saved(n) => f.setups.iter().find(|x| x.name == *n), Pick::Ai => f.setups.iter().find(|x| x.name == known::AI), _ => None };
        let ready = match s.pick { Pick::Goal(k) => f.ready.iter().find(|r| r.goal == k), _ => None };
        let typed = s.fps.trim().parse::<f32>().ok().filter(|v| (20.0..=500.0).contains(v));
        let goal = match s.pick { Pick::Goal(k) => k.fps(f.hz, p.cap), Pick::Own => typed.unwrap_or(Goal::Screen.fps(f.hz, p.cap)), _ => saved.map_or(0.0, |x| x.fps) };
        let test = |ui: &mut Ui, me: &mut Self, first: bool| {
            if playing { if ui.add_enabled(!busy, Button::new(if first { "Test one minute in the game" } else { "Test again" })).on_hover_text("Go back to the game and keep moving, also through busy places. The result is saved here.").clicked() { me.cmd(Cmd::Tune { ai: false }); } }
            else { let k = &me.cfg.key_tune; t.dim(ui, format!("{} start the game, walk through a busy place and press {}. Vanta measures one minute and saves the result here.", if first { "This game was not tested yet:" } else { "To test again:" }, if k.is_empty() { "Tune in Vanta" } else { k })); }
        };
        match s.pick {
            // Values without a measurement would only be a guess.
            Pick::Goal(_) if ready.is_none() => { test(ui, self, true); return; }
            Pick::Ai if saved.is_none_or(|x| x.values.is_empty()) => return,
            _ => {}
        }
        let from = ready.map_or(0, |r| r.when) + saved.map_or(0, |x| x.when.max(x.tested));
        if s.at.as_ref().is_none_or(|a| a.len() != l.len()) || s.from != from {
            s.from = from;
            s.at = Some(match (ready, saved) {
                (Some(r), _) => known::places(p, &r.at),
                (_, Some(x)) => x.places(p),
                // Custom without a typed goal starts from what the game has now.
                _ if typed.is_some() && known.is_some() => tune::ready(l, known, goal, None, f.scale, None),
                _ => l.iter().map(|x| x.at).collect(),
            });
        }
        let at = s.at.as_mut().unwrap();
        if let Some(r) = ready {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("About {:.0} FPS", r.fps)).font(bold(18.0)).color(if r.fps < goal * 0.93 { WARM } else { t.accent }));
                let day = day_text(r.when);
                let day = if day == "Today" || day == "Yesterday" { day.to_lowercase() } else { format!("on {day}") };
                t.dim(ui, format!("{}{}", if r.fps < goal * 0.93 { format!("{goal:.0} FPS is out of reach. ") } else { String::new() }, if r.tested { format!("Saved from the one minute test {day}.") } else { format!("Estimated from a session {day}. The one minute test makes it exact.") }));
            });
        } else if let Some((shot, base)) = known {
            ui.horizontal(|ui| { ui.label(RichText::new(format!("About {:.0} FPS", tune::expected(l, shot, base, at, f.scale))).font(bold(18.0)).color(t.accent)); t.dim(ui, "An estimate from your measured FPS."); });
        }
        let mut edited = false;
        let two = ui.available_width() > 760.0;
        Grid::new("values").num_columns(if two { 4 } else { 2 }).spacing(vec2(14.0, 6.0)).show(ui, |ui| {
            for (i, x) in l.iter().enumerate() {
                let differs = at[i] != x.at;
                let now = if x.sure { x.steps[x.at].label.as_str() } else { "Game default" };
                cell(ui, 170.0, RichText::new(&x.name).color(if differs { t.text } else { t.dim })).on_hover_text(match saved.and_then(|s| s.why.iter().find(|w| w.0 == x.id)) { Some(w) => format!("Now: {now}\n{}", w.1), None => format!("Now: {now}") });
                let show = if !differs && !x.sure { now } else { x.steps[at[i]].label.as_str() };
                ComboBox::from_id_salt(("value", &x.id)).width(170.0).selected_text(RichText::new(show).color(if differs { t.accent } else { t.text })).show_ui(ui, |ui| for (n, k) in x.steps.iter().enumerate().rev() { edited |= ui.selectable_value(&mut at[i], n, &k.label).changed(); });
                if !two || i % 2 == 1 { ui.end_row(); }
            }
        });
        // The dearest first. What is free is worth knowing too.
        let mut paid: Vec<(f32, String)> = l.iter().flat_map(|x| x.known_costs().into_iter().map(|(n, c)| (c, format!("{} {n} {}", x.name, if c > 0.0 { format!("{:.0}%", (c * 100.0).max(1.0)) } else { "free".into() })))).collect();
        paid.sort_by(|a, b| b.0.total_cmp(&a.0));
        if !paid.is_empty() { t.dim(ui, format!("Measured cost of single steps on this PC: {}.", paid.into_iter().map(|p| p.1).collect::<Vec<_>>().join(", "))); }
        let same = l.iter().zip(at.iter()).all(|(x, a)| x.at == *a);
        let values: Vec<(String, String)> = l.iter().zip(at.iter()).filter(|(x, a)| x.sure || x.at != **a).map(|(x, &a)| (x.id.clone(), x.steps[a].label.clone())).collect();
        t.dim(ui, if same { "The game is set like this now." } else { "Coloured values differ from what the game has now. Nothing changes until you press Use." });
        if s.pick == Pick::Goal(Goal::Speed) { t.dim(ui, "For the lowest delay, also turn V-Sync and frame generation off in the game's menu, and NVIDIA Reflex on if it is there."); }
        ui.horizontal(|ui| {
            if ui.add_enabled_ui(!f.stop && !same, |ui| t.primary(ui, if playing { "Use and restart" } else { "Use" })).inner.on_hover_text(if playing { "Save in your game first. Vanta closes it, sets this and starts it again." } else { "For the next start of the game" }).clicked() {
                // A saved setup also holds values without steps, so it is used as it is.
                let name = match &s.pick { Pick::Goal(Goal::Screen) => "Match my screen", Pick::Goal(Goal::Speed) => "Highest FPS", Pick::Goal(Goal::Looks) => "Best picture", Pick::Ai => known::AI, _ => "Your setup" }.to_string();
                match &s.pick { Pick::Saved(n) => self.cmd(Cmd::SetupUse { id: g.id.clone(), name: n.clone() }), _ => self.cmd(Cmd::SetupApply { id: g.id.clone(), name, values: values.clone(), fps: goal }) }
                s.again();
            }
            if s.pick == Pick::Own {
                ui.add_space(14.0);
                let e = field(ui, TextEdit::singleline(&mut s.name).hint_text("Name").char_limit(40).desired_width(170.0));
                let ok = !s.name.trim().is_empty() && s.name.trim() != known::AI && !f.stop;
                let enter = e.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if ui.add_enabled(ok, Button::new("Save as setup")).clicked() || enter && ok {
                    let (id, name) = (g.id.clone(), std::mem::take(&mut s.name).trim().to_string());
                    // What the game has now is saved whole, with the FPS measured with it.
                    self.cmd(if same { Cmd::SetupSave { id, name } } else { Cmd::SetupKeep { id, name, values, fps: goal } });
                    s.again();
                }
            }
        });
        // The test always improves the setup in use, and the page says which one that is.
        if ready.is_some() && f.on_ai { t.dim(ui, "The AI preset is in use, so a test in the game improves that one. Press Use here first to test this list."); }
        else if ready.is_some() || s.pick == Pick::Ai && f.on_ai { test(ui, self, false); }
        // The AI preset may be changed. Everything else keeps its values, and the change becomes a custom list.
        if edited && s.pick != Pick::Ai { s.pick = Pick::Own; s.from = 0; }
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

/// What an AI said besides the values Vanta can set.
fn advice(ui: &mut Ui, t: &Skin, x: &Setup) {
    if !x.tips.is_empty() {
        ui.label(RichText::new("Set these in the game's own menu").font(bold(16.0)));
        for k in &x.tips { ui.horizontal(|ui| { cell(ui, 190.0, &k.name); cell(ui, 190.0, RichText::new(&k.value).color(t.accent)); ui.add(Label::new(RichText::new(&k.why).color(t.dim).size(13.5)).truncate()); }); }
    }
    if !x.sources.is_empty() { ui.horizontal_wrapped(|ui| { t.dim(ui, "From:"); for (n, u) in x.sources.iter().take(3) { if ui.link(RichText::new(n).size(13.5)).clicked() && u.starts_with("https://") { let u = u.clone(); thread::spawn(move || win::shell_open(&u, "", false)); } } }); }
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
