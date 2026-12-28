//! The Tune page: measure a game, look at the suggested settings, apply them and compare.
use super::{App, Data, Page, look::*};
use crate::{config::Aim, core::Cmd, history::day_text, tune::{self, Change, Record, Shot, Tip}, tuner::{self, Stage, Tuning}, win};
use egui::*;
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Tuned { rev: Option<u32>, all: BTreeMap<String, Record>, answer: String, wrong: bool }

const GOOD: Color32 = Color32::from_rgb(92, 224, 150);

fn numbers(ui: &mut Ui, t: &Skin, a: Option<&Shot>, b: Option<&Shot>, target: f32) {
    let one = |f: fn(&Shot) -> f32| match (a, b) { (Some(a), Some(b)) => format!("{:.0} to {:.0}", f(a), f(b)), (Some(a), _) => format!("{:.0}", f(a)), _ => "--".into() };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 40.0;
        stat(ui, t, if b.is_some() { "FPS, before and after" } else { "FPS now" }, one(|s| s.fps), t.accent);
        stat(ui, t, "1% low", one(|s| s.low1), t.text);
        if let Some(s) = b.or(a) {
            stat(ui, t, "Graphics card", s.gpu.map_or("--".into(), |g| format!("{g:.0}%")), t.text);
            stat(ui, t, "Processor", format!("{:.0}%", s.cpu), t.text);
            if let Some((u, m)) = s.vram.zip(s.vram_total) { stat(ui, t, "Video memory", format!("{u:.1} / {m:.0} GB"), t.text); }
        }
        if target > 0.0 { stat(ui, t, "Goal", format!("{target:.0} FPS"), t.text); }
    });
}

fn row(ui: &mut Ui, t: &Skin, name: &str, from: &str, to: &str, why: &str, up: Option<bool>) {
    ui.horizontal(|ui| {
        cell(ui, 230.0, RichText::new(name).font(bold(17.0)));
        if !from.is_empty() { cell(ui, 130.0, RichText::new(from).color(t.dim)); }
        cell(ui, 170.0, RichText::new(to).font(bold(17.0)).color(match up { Some(true) => GOOD, _ => t.accent }));
        ui.add(Label::new(RichText::new(why).color(t.dim).size(14.0)).truncate());
    });
}
fn changes(ui: &mut Ui, t: &Skin, all: &[Change]) { for c in all { row(ui, t, &c.name, &c.from, &c.to, &c.why, None); } }
fn tips(ui: &mut Ui, t: &Skin, all: &[Tip]) { for c in all { row(ui, t, &c.name, "", &c.value, &c.why, None); } }

impl App {
    fn tuned(&mut self, rev: u32) -> &mut Tuned { if self.tuned.rev != Some(rev) { self.tuned.rev = Some(rev); self.tuned.all = tune::records(); } &mut self.tuned }

    /// The button on a game's own page.
    pub fn tune_button(&mut self, ui: &mut Ui, d: &Data, g: &crate::library::Game) {
        let done = self.tuned(d.live.tune.rev).all.contains_key(&g.id);
        if ui.button(if done { "Tuned" } else { "Tune" }).on_hover_text("Finds the best graphics settings for this PC").clicked() { self.page = Page::Tune; self.leave_game(); }
    }

    pub fn tune_page(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        self.permission(ui, t, d);
        let s = d.live.tune.clone();
        match s.stage {
            Stage::Idle | Stage::Failed => self.tune_start(ui, t, d, &s),
            Stage::Measure | Stage::Check => { t.card(ui, |ui| {
                t.title(ui, &format!("Measuring {}", s.game));
                ui.label(RichText::new(format!("{:.0} s left", s.left.ceil())).font(num(34.0)).color(t.accent));
                ui.add(ProgressBar::new(1.0 - s.left / tuner::SECS).fill(t.accent));
                t.dim(ui, "Go back to the game and keep playing. The countdown runs only while the game is in front.");
                if ui.button("Stop").clicked() { self.cmd(Cmd::TuneStop); }
            }); }
            Stage::Think => { t.card(ui, |ui| { t.title(ui, if s.ai { "Reading guides and asking Gemini" } else { "Choosing settings" }); numbers(ui, t, s.before.as_ref(), None, 0.0); if s.ai { t.dim(ui, "This usually takes under a minute. You can keep playing."); } }); }
            Stage::Plan => self.tune_plan(ui, t, &s),
            Stage::Setting => { t.card(ui, |ui| {
                t.title(ui, "Setting the game's menu");
                t.dim(ui, "Switch to the game now and let go of the mouse and keys. Vanta reads the menu, sets each value and stops if you leave the game.");
                if ui.button("Stop").clicked() { self.cmd(Cmd::TuneStop); }
            }); }
            Stage::Closing | Stage::Starting => { t.card(ui, |ui| {
                t.title(ui, if s.stage == Stage::Closing { "Waiting for the game to close" } else { "Starting the game again" });
                t.dim(ui, if s.stage == Stage::Closing { "If it is still open, save and quit it yourself. Vanta never forces it and goes on as soon as it is closed." } else { "This can take a minute." });
                if s.stage == Stage::Closing && ui.button("Cancel").clicked() { self.cmd(Cmd::TuneStop); }
            }); }
            Stage::Again => { t.card(ui, |ui| {
                t.title(ui, "Now go back to the same place");
                t.dim(ui, format!("Play the same scene as before, so the comparison is fair.{}", if self.cfg.key_tune.is_empty() { String::new() } else { format!(" Then press {} in the game.", self.cfg.key_tune) }));
                if !s.note.is_empty() { ui.label(&s.note); }
                ui.horizontal(|ui| {
                    if ui.add_enabled_ui(d.live.game.is_some(), |ui| t.primary(ui, "Measure again")).inner.clicked() { self.cmd(Cmd::Tune { ai: s.ai }); }
                    if ui.button("Skip this").clicked() { self.cmd(Cmd::TuneStop); }
                    if s.live && ui.button("Undo in the game").on_hover_text("Switch to the game within a minute").clicked() { self.cmd(Cmd::TuneLive); }
                    if s.auto && !s.live && ui.button("Undo and restart").on_hover_text("Closes the game, puts the old settings back and starts it again").clicked() { self.cmd(Cmd::TuneBack); }
                });
            }); }
            Stage::Done => {
                t.card(ui, |ui| {
                    t.title(ui, &if s.worse { format!("{} got slower", s.game) } else { format!("{} is tuned", s.game) });
                    numbers(ui, t, s.before.as_ref(), s.after.as_ref(), s.target);
                    if !s.note.is_empty() { ui.add_space(4.0); ui.label(if s.worse { RichText::new(&s.note).color(WARM) } else { RichText::new(&s.note) }); }
                    if s.worse && s.auto && !s.live { t.dim(ui, "Save in your game first. Vanta closes it and starts it again."); }
                    ui.horizontal(|ui| {
                        if s.worse {
                            if s.live && t.primary(ui, "Put old settings back in the game").on_hover_text("Switch to the game within a minute").clicked() { self.cmd(Cmd::TuneLive); }
                            if s.auto && !s.live && t.primary(ui, "Put old settings back and restart").clicked() { self.cmd(Cmd::TuneBack); }
                            if ui.button("Measure again").clicked() { self.cmd(Cmd::TuneReady); }
                            if ui.button(if s.auto { "Keep the new ones" } else { "Finish" }).clicked() { self.cmd(Cmd::TuneStop); }
                            return;
                        }
                        if t.primary(ui, "Finish").clicked() { self.cmd(Cmd::TuneStop); }
                        if ui.add_enabled(d.live.game.is_some(), Button::new("Tune again")).clicked() { self.cmd(Cmd::Tune { ai: s.ai }); }
                    });
                });
            }
        }
        if matches!(s.stage, Stage::Plan | Stage::Done) { self.chat_answer(ui, t); }
        if !s.stage.busy() { self.tuned_list(ui, t, d); }
    }

    fn tune_start(&mut self, ui: &mut Ui, t: &Skin, d: &Data, s: &Tuning) {
        let game = d.live.game.clone();
        t.card(ui, |ui| {
            t.title(ui, &game.as_ref().map_or("Tune a game".to_string(), |g| format!("Tune {g}")));
            if s.stage == Stage::Failed { ui.label(RichText::new(&s.note).color(WARM)); }
            t.dim(ui, "Finds the settings that look best at a steady speed on this PC. Vanta measures 45 seconds of play, shows what it would change, and does nothing until you agree.");
            ui.add_space(4.0);
            let h = choice(ui, "Goal", &mut self.cfg.tune_aim, &[(Aim::Looks, "Best picture, 60 FPS"), (Aim::Balanced, "Balanced"), (Aim::Speed, "Highest FPS")]);
            self.changed(h);
            t.dim(ui, match self.cfg.tune_aim { Aim::Looks => "Up to 60 FPS. The rest goes into the picture.", Aim::Balanced => "As fast as your screen shows, up to 100 FPS.", Aim::Speed => "As fast as your screen shows, up to 240 FPS." });
            ui.add_space(6.0);
            ui.add_enabled_ui(game.is_some() && (d.ready || d.live.fps > 0.0), |ui| ui.horizontal(|ui| {
                if t.primary(ui, "Tune this game").on_hover_text("Uses measurements and Vanta's own rules. Nothing is sent anywhere.").clicked() { self.cmd(Cmd::Tune { ai: false }); }
                if ui.button("Tune with AI").on_hover_text("Also reads player guides and asks Gemini").clicked() { self.cmd(Cmd::Tune { ai: true }); }
            }));
            if game.is_none() { t.dim(ui, format!("Start a game and go to a normal scene.{}", if self.cfg.key_tune.is_empty() { String::new() } else { format!(" In the game you can also press {}.", self.cfg.key_tune) })); }
            t.dim(ui, "Tune with AI sends the game's name, its graphics settings, your FPS and the names of your graphics card and processor to Google.");
        });
        t.section(ui, "How it works", "", |ui| {
            t.dim(ui, "Crimson Desert: Vanta sets the values in the game's own menu while it runs. It reads the menu on the screen, without AI. No restart.");
            t.dim(ui, "Other known games: Vanta writes the settings file itself. The game must close for that, because games read this file only when they start. A copy of the old file is kept, and Undo brings the old settings back.");
            t.dim(ui, "Other games and games with anti-cheat: Vanta lists what to set in the game's own menu, with a button to restart the game if it asks for that. Then it measures again. You can go on round after round, until the game holds your screen's speed with a good 1% low. Settings never go below the point where the game starts to look bad. If the game got slower, Vanta says so and offers the way back.");
        });
    }

    fn tune_plan(&mut self, ui: &mut Ui, t: &Skin, s: &Tuning) {
        t.card(ui, |ui| {
            t.title(ui, &if s.auto { format!("Suggested for {}", s.game) } else { format!("Set these in {}", s.game) });
            numbers(ui, t, s.before.as_ref(), s.after.as_ref(), s.target);
            if !s.note.is_empty() { ui.add_space(4.0); ui.label(&s.note); }
            ui.add_space(8.0);
            changes(ui, t, &s.changes);
            if !s.tips.is_empty() {
                if s.auto { ui.add_space(8.0); ui.label(RichText::new("Set these yourself in the game's menu").font(bold(17.0))); }
                tips(ui, t, &s.tips);
            }
            ui.add_space(10.0);
            if s.live { t.dim(ui, format!("Without a restart: go back to the game and press {}. Vanta opens the game's settings and sets them there. The game must be in English.", if self.cfg.key_tune.is_empty() { "the button below first" } else { &self.cfg.key_tune })); }
            else if s.auto { ui.label(RichText::new("Save in your game first. Vanta then closes it, changes the settings and starts it again.").color(WARM)); }
            ui.horizontal(|ui| {
                if s.live {
                    if t.primary(ui, "Set them in the game").on_hover_text("Switch to the game within a minute").clicked() { self.cmd(Cmd::TuneLive); }
                    if s.auto && ui.button("Change the file and restart").on_hover_text("Save in your game first. Vanta closes it, changes the settings file and starts it again.").clicked() { self.cmd(Cmd::TuneApply); }
                    if ui.button("I set them. Measure again").clicked() { self.cmd(Cmd::TuneReady); }
                }
                else if s.auto { if t.primary(ui, "I saved. Apply and restart").clicked() { self.cmd(Cmd::TuneApply); } }
                else if t.primary(ui, "I set them. Measure again").clicked() { self.cmd(Cmd::TuneReady); }
                if !s.auto && !s.live && ui.button("Restart the game").on_hover_text("For games that use new settings only after a restart. Save first.").clicked() { self.cmd(Cmd::TuneRestart); }
                if ui.button("Cancel").clicked() { self.cmd(Cmd::TuneStop); }
            });
        });
        if !s.sources.is_empty() {
            t.section(ui, "Read for this", "", |ui| for (name, url) in &s.sources {
                if ui.add(Label::new(RichText::new(name).color(t.accent)).selectable(false).sense(Sense::click())).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(url).clicked() && url.starts_with("https://") { let u = url.clone(); std::thread::spawn(move || win::shell_open(&u, "", false)); }
            });
        }
    }

    /// ChatGPT has no free way in for programs, so its answer comes back by copy and paste.
    fn chat_answer(&mut self, ui: &mut Ui, t: &Skin) {
        t.section(ui, "Use ChatGPT instead", "It searches the web itself.", |ui| {
            t.dim(ui, "Opens ChatGPT with your question filled in. Press send, then the copy button under the answer. Vanta takes the answer from the clipboard and closes ChatGPT. You can also paste it here.");
            ui.horizontal(|ui| {
                if ui.button("Ask ChatGPT").clicked() { self.cmd(Cmd::TuneChat); }
                let r = field(ui, TextEdit::singleline(&mut self.tuned.answer).hint_text("Paste the answer here").desired_width(360.0));
                if r.changed() {
                    self.tuned.wrong = false;
                    let text = std::mem::take(&mut self.tuned.answer);
                    if tuner::Advice::read(&text).is_ok() { self.cmd(Cmd::TuneAnswer { text }); self.say("Answer taken over"); }
                    else { self.tuned.wrong = text.len() > 20; self.tuned.answer = text; }
                }
            });
            if self.tuned.wrong { ui.label(RichText::new("No settings found in this text. Copy the whole answer.").color(WARM)); }
        });
    }

    fn tuned_list(&mut self, ui: &mut Ui, t: &Skin, d: &Data) {
        let all = self.tuned(d.live.tune.rev).all.clone();
        if all.is_empty() { return; }
        t.section(ui, "Tuned games", "", |ui| for (id, r) in &all {
            ui.horizontal(|ui| {
                cell(ui, 260.0, RichText::new(&r.game).font(bold(17.0)));
                cell(ui, 110.0, RichText::new(day_text(r.when)).color(t.dim));
                cell(ui, 170.0, r.after.map_or(format!("{:.0} FPS before", r.before.fps), |a| format!("{:.0} to {:.0} FPS", r.before.fps, a.fps)));
                cell(ui, 110.0, RichText::new(format!("{} changes", r.changes.len())).color(t.dim)).on_hover_text(r.changes.iter().map(|c| format!("{}: {} to {}", c.name, c.from, c.to)).collect::<Vec<_>>().join("\n"));
                if ui.button("Undo").on_hover_text("Puts the old settings back. Close the game first.").clicked() { self.cmd(Cmd::TuneUndo { id: id.clone() }); }
            });
        });
    }
}
