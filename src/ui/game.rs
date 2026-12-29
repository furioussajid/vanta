//! The page of one game: play it, your times, pictures and trailers, what it is, its price and a few facts.
use super::{App, Data, Page, art::{self, Kind}, info::Info, look::*, media::{Player, SIZE}, pages::{Picker, PickFor, line}, play::glow};
use crate::{config::ThemeKind, history::{clock_text, date_text, day_text, length_text, local}, library::Game, win};
use egui::*;

/// What the picture area shows.
#[derive(Default)]
pub struct Stage { game: String, at: usize, player: Option<Player>, mute: bool }

/// Green, amber or red, the way review sites show it.
fn score_color(s: u32) -> Color32 { if s >= 75 { Color32::from_rgb(92, 200, 90) } else if s >= 50 { WARM } else { HOT } }
fn open(url: String) { std::thread::spawn(move || win::shell_open(&url, "", false)); }
/// Fills the area without stretching.
fn fill(ui: &Ui, x: &TextureHandle, r: Rect, rad: u8, tint: Color32) {
    let s = x.resolution_vec2();
    let k = (r.width() / s.x).max(r.height() / s.y);
    Image::new(x).uv(Rect::from_center_size(pos2(0.5, 0.5), r.size() / (s * k))).tint(tint).corner_radius(rad).paint_at(ui, r);
}
fn triangle(p: &Painter, c: Pos2, s: f32, col: Color32) { p.add(Shape::convex_polygon(vec![c + vec2(-s * 0.7, -s), c + vec2(s, 0.0), c + vec2(-s * 0.7, s)], col, Stroke::NONE)); }

impl App {
    /// Leaving the page stops the trailer and frees its pictures.
    pub fn close_stage(&mut self) { if !self.stage.game.is_empty() { self.stage = Stage { mute: self.stage.mute, ..Default::default() }; self.pics.clear(); } }

    /// The game's wide picture. Darker where words sit.
    pub fn banner(&mut self, ui: &mut Ui, t: &Skin, g: &Game, r: Rect) {
        let rad = t.radius.min(16);
        let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
        p.rect_filled(r, rad, t.card);
        let x = self.art.get(ui.ctx(), g, Kind::Hero);
        let k = ui.ctx().animate_bool(Id::unique(("banner", &g.id)), x.is_some());
        if let Some(x) = x {
            let s = x.resolution_vec2();
            let z = (r.width() / s.x).max(r.height() / s.y);
            // Faces and logos sit in the upper part of most wide pictures.
            let show = r.size() / (s * z);
            Image::new(&x).uv(Rect::from_min_size(pos2((1.0 - show.x) / 2.0, (1.0 - show.y) * 0.3), show)).tint(Color32::WHITE.gamma_multiply(k)).corner_radius(rad).paint_at(ui, r);
        } else { glow(&p, r.right_center(), r.height() * 1.4, t.accent.gamma_multiply(0.16)); }
        let (dark, clear) = (t.bg.gamma_multiply(0.94), Color32::TRANSPARENT);
        let shade = |a: Rect, c: [Color32; 4]| {
            let mut m = Mesh::default();
            for (q, c) in [a.left_top(), a.right_top(), a.left_bottom(), a.right_bottom()].into_iter().zip(c) { m.colored_vertex(q, c); }
            m.add_triangle(0, 1, 2);
            m.add_triangle(1, 2, 3);
            p.add(m);
        };
        shade(r.with_max_x(r.left() + r.width() * 0.62), [dark.gamma_multiply(0.75), clear, dark, clear]);
        shade(r.with_min_y(r.bottom() - r.height() * 0.55), [clear, clear, dark, dark.gamma_multiply(0.8)]);
        p.rect_stroke(r, rad, Stroke::new(1.0, t.line.gamma_multiply(0.8)), StrokeKind::Inside);
    }

    pub fn game_page(&mut self, ui: &mut Ui, t: &Skin, d: &Data, g: &Game) {
        if self.stage.game != g.id { self.close_stage(); self.stage.game = g.id.clone(); }
        let here = g.store != "Past";
        self.sizes.look(ui.ctx(), &d.games);
        let web = self.infos.get(ui.ctx(), g, self.cfg.art_web, &self.cfg.region()).cloned();
        let busy = web.is_none();
        let i = self.merged(g, web.unwrap_or_default());
        self.head(ui, t, d, g, &i, here);
        ui.add_space(18.0);
        self.numbers_row(ui, t, d, g, &i);
        ui.add_space(22.0);

        let gap = 28.0;
        let wide = ui.available_width();
        let left = ((wide - gap) * 0.62).round();
        let media = !i.films.is_empty() || !i.shots.is_empty() || busy;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if media { ui.allocate_ui_with_layout(vec2(left, 0.0), Layout::top_down(Align::Min), |ui| { ui.set_width(left); self.stage_view(ui, t, &i, busy); }); ui.add_space(gap); }
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 0.0), Layout::top_down(Align::Min), |ui| { ui.set_width(ui.available_width()); self.about(ui, t, &i, busy); });
        });

        if !i.facts.is_empty() {
            ui.add_space(24.0);
            t.title(ui, "Did you know");
            ui.add_space(4.0);
            let n = i.facts.len() as f32;
            let w = (wide - gap * (n - 1.0)) / n;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for f in &i.facts { ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(w);
                    let r = Frame::new().inner_margin(Margin { left: 16, right: 0, top: 2, bottom: 2 }).show(ui, |ui| { ui.set_width(w - 16.0); ui.add(Label::new(RichText::new(f).size(16.0)).wrap()); }).response.rect;
                    ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(3.0, r.height())), 0, t.accent);
                }); }
            });
            ui.add_space(4.0);
            t.dim(ui, "From Wikipedia.");
        }
        self.sessions(ui, t, d, g);
        if here { ui.add_space(14.0); self.more_about(ui, t, d, g); }
    }

    /// Galaxy's own record fills in at once and stays, so nothing jumps when the web answers.
    fn merged(&self, g: &Game, mut i: Info) -> Info {
        let h = self.shelf.history().clone();
        let Some(p) = h.record(g) else { return i };
        if !p.about.is_empty() { i.about = p.about.clone(); i.from = "GOG".into(); }
        for (a, b) in [(&p.genres, &mut i.genres), (&p.developers, &mut i.developers), (&p.publishers, &mut i.publishers)] { if !a.is_empty() { *b = a.clone(); } }
        if p.released > 0 { i.released_at = p.released; }
        if i.score == 0 && p.score > 0.0 { i.score = p.score.round() as u32; i.metacritic = false; }
        if i.average == 0 { i.average = p.average; }
        if i.steam.is_empty() { i.steam = p.steam.clone(); }
        i
    }

    fn head(&mut self, ui: &mut Ui, t: &Skin, d: &Data, g: &Game, i: &Info, here: bool) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 236.0), Sense::hover());
        self.banner(ui, t, g, r);
        let x = r.left() + 26.0;
        ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(r.min + vec2(16.0, 16.0), vec2(120.0, 34.0)))).scope(|ui| if ui.button("Back").clicked() { self.open = None; });
        let year = if i.released_at > 0 { crate::history::year(i.released_at).to_string() } else { i.released.rsplit(' ').next().unwrap_or("").to_string() };
        let under = [i.developers.first().cloned().unwrap_or_default(), year, i.genres.iter().take(2).cloned().collect::<Vec<_>>().join(", ")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("   |   ");
        line(ui, &g.name, hero(38.0), t.text, pos2(x, r.bottom() - 120.0), r.width() - 52.0);
        line(ui, &under, FontId::proportional(15.0), t.text.gamma_multiply(0.85), pos2(x, r.bottom() - 84.0), r.width() - 52.0);
        ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(pos2(x, r.bottom() - 60.0), vec2(r.width() - 52.0, 36.0)))).scope(|ui| ui.horizontal(|ui| {
            if here {
                if d.live.game.as_ref() == Some(&g.name) { ui.label(RichText::new("Playing now").font(bold(18.0)).color(t.accent)); } else if t.primary(ui, "  Play  ").clicked() { self.play_game(&g.id); }
                self.tune_button(ui, d, g);
                if ui.button("Options").on_hover_text("How it starts, its name, picture and play time").clicked() { self.options = Some(g.id.clone()); }
            } else {
                if t.primary(ui, "Add its program file").on_hover_text("If it is installed on this PC, choose its program to play it from here").clicked() { self.choose_file(ui.ctx(), PickFor::Past); }
                if ui.button("Change artwork").clicked() { self.picker = Some(Picker::new(ui.ctx(), g, Kind::Cover)); }
            }
            if self.ask_delete.as_ref() == Some(&g.id) { self.uninstall_button(ui, g); } else { self.more_menu(ui, t, g, here); }
        }));
    }

    /// What is rarely needed waits behind three dots.
    fn more_menu(&mut self, ui: &mut Ui, t: &Skin, g: &Game, here: bool) {
        let b = ui.add(Button::new("").min_size(vec2(40.0, 0.0))).on_hover_text("More");
        b.widget_info(|| WidgetInfo::labeled(Role::Button, true, "More"));
        for i in -1..=1 { ui.painter().circle_filled(b.rect.center() + vec2(i as f32 * 7.0, 0.0), 2.0, t.text); }
        let (mut folder, mut gone, mut off) = (false, false, false);
        Popup::menu(&b).show(|ui| {
            ui.set_min_width(190.0);
            if here {
                folder = ui.button("Open folder").clicked();
                off = ui.button("Hide from Games").on_hover_text("It stays installed. Removed games brings it back.").clicked();
                ui.separator();
                gone = ui.button(RichText::new("Uninstall").color(HOT)).on_hover_text(if g.store == "Steam" { "Steam asks first" } else { "Asks first, then starts the game's own uninstaller" }).clicked();
            } else { off = ui.button("Hide from this list").on_hover_text("Its history stays.").clicked(); }
        });
        if folder { self.open_folder(g); }
        if gone { self.uninstall(g); }
        if off { self.remove_game(g); }
    }

    fn numbers_row(&mut self, ui: &mut Ui, t: &Skin, d: &Data, g: &Game, i: &Info) {
        let s = self.shelf.of(g);
        let from = s.source();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(44.0, 12.0);
            stat(ui, t, if from.is_empty() { "Your time".into() } else { format!("Your time, {from}") }.as_str(), if s.minutes > 0 { length_text(s.minutes) } else if s.last > 0 { "Under 1 min".into() } else { "--".into() }, t.accent);
            stat(ui, t, "Last played", if s.last > 0 { day_text(s.last) } else if s.minutes > 0 { "Unknown".into() } else { "Not yet".into() }, t.text);
            if i.average > 0 { stat(ui, t, "Average player", length_text(i.average), t.text); }
            if i.score > 0 { stat(ui, t, if i.metacritic { "Metacritic" } else { "Critics" }, i.score.to_string(), score_color(i.score)); }
            if i.liked > 0 { stat(ui, t, "Players who like it", format!("{}%", i.liked), score_color(i.liked)); }
            if g.store != "Past" && let Some(b) = self.sizes.of(&g.id) { stat(ui, t, &match super::storage::drive(g) { d if d.is_empty() => "Installed".to_string(), d => format!("Installed on {d}") }, super::storage::size_text(b), t.text); }
            let h = self.shelf.history().clone();
            if let Some(r) = h.sessions(g).iter().find_map(|p| report(d, p)).filter(|r| r.fps > 0.0) { stat(ui, t, "FPS last time", format!("{:.0}", r.fps), t.text); }
        });
        if s.minutes == 0 && g.store == "Epic" && !crate::epic::signed_in() {
            ui.add_space(6.0);
            ui.horizontal(|ui| { t.dim(ui, "Epic keeps play time in your account."); if ui.button("Connect Epic Games").clicked() { crate::core::spawn_self("--epic-sign-in"); } });
        }
    }

    /// One large picture or trailer, with the others under it.
    fn stage_view(&mut self, ui: &mut Ui, t: &Skin, i: &Info, busy: bool) {
        let w = ui.available_width();
        let (r, resp) = ui.allocate_exact_size(vec2(w, (w * SIZE[1] as f32 / SIZE[0] as f32).round()), Sense::click());
        let rad = t.radius.min(12);
        ui.painter().rect_filled(r, rad, t.card);
        let n = i.films.len() + i.shots.len();
        if n == 0 { if busy { ui.painter().text(r.center(), Align2::CENTER_CENTER, "Looking for pictures", FontId::proportional(15.0), t.dim); } return; }
        self.stage.at = self.stage.at.min(n - 1);
        let ctx = ui.ctx().clone();
        let film = i.films.get(self.stage.at);
        let level = if self.stage.mute { 0.0 } else { self.cfg.level() };
        let mut running = false;
        if let Some(f) = film {
            if self.stage.player.as_ref().is_some_and(|p| p.url != f.url) { self.stage.player = None; }
            match &mut self.stage.player {
                Some(p) => match p.frame(&ctx) {
                    Some(x) if !p.ended => { running = true; fill(ui, &x, r, rad, Color32::WHITE); }
                    _ if p.failed => { ui.painter().text(r.center(), Align2::CENTER_CENTER, "This trailer cannot be played right now", FontId::proportional(16.0), t.text); }
                    None if !p.ended => { running = true; if let Some(x) = self.pics.get(&ctx, &f.small, 960) { fill(ui, &x, r, rad, Color32::from_gray(110)); } ui.painter().text(r.center(), Align2::CENTER_CENTER, "Loading trailer", bold(18.0), t.text); }
                    _ => {}
                },
                None => {}
            }
            if self.stage.player.as_ref().is_some_and(|p| p.ended) { self.stage.player = None; }
        } else { self.stage.player = None; }
        if !running && !self.stage.player.as_ref().is_some_and(|p| p.failed) {
            let (small, big) = match film { Some(f) => (&f.small, &f.small), None => { let s = &i.shots[self.stage.at - i.films.len()]; (&s.0, &s.1) } };
            // The small copy stands in until the sharp one is there.
            if let Some(x) = self.pics.get(&ctx, big, 960).or_else(|| self.pics.get(&ctx, small, 960)) { fill(ui, &x, r, rad, Color32::WHITE); }
        }
        let over = ui.rect_contains_pointer(r);
        let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
        if let Some(f) = film && !running {
            let k = ctx.animate_bool(resp.id, over);
            p.circle_filled(r.center(), 36.0 + 3.0 * k, Color32::from_black_alpha(170));
            p.circle_stroke(r.center(), 36.0 + 3.0 * k, Stroke::new(2.0, t.text.lerp_to_gamma(t.accent, k)));
            triangle(&p, r.center() + vec2(2.0, 0.0), 14.0, t.text.lerp_to_gamma(t.accent, k));
            let name = if f.youtube { format!("{}, opens YouTube", f.name) } else { f.name.clone() };
            let gal = p.layout_no_wrap(name, bold(16.0), t.text);
            let b = Rect::from_min_size(pos2(r.left() + 12.0, r.bottom() - gal.size().y - 20.0), gal.size() + vec2(16.0, 8.0));
            p.rect_filled(b, t.radius.min(6), Color32::from_black_alpha(170));
            p.galley(b.min + vec2(8.0, 4.0), gal, t.text);
        }
        // Small controls appear with the pointer.
        let mut used = false;
        if over {
            let mut arrow = |ui: &mut Ui, right: bool| {
                let c = pos2(if right { r.right() - 30.0 } else { r.left() + 30.0 }, r.center().y);
                let b = ui.interact(Rect::from_center_size(c, vec2(40.0, 64.0)), Id::unique(("arrow", right)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                b.widget_info(|| WidgetInfo::labeled(Role::Button, true, if right { "Next" } else { "Previous" }));
                p.rect_filled(Rect::from_center_size(c, vec2(36.0, 52.0)), t.radius.min(8), Color32::from_black_alpha(if b.hovered() { 210 } else { 140 }));
                let s = if right { 1.0 } else { -1.0 };
                for y in [-9.0, 9.0] { p.line_segment([c + vec2(-4.0 * s, y), c + vec2(5.0 * s, 0.0)], Stroke::new(2.6, t.text)); }
                used |= b.contains_pointer();
                b.clicked()
            };
            if n > 1 { if arrow(ui, true) { self.stage.at = (self.stage.at + 1) % n; self.stage.player = None; } if arrow(ui, false) { self.stage.at = (self.stage.at + n - 1) % n; self.stage.player = None; } }
            if running && self.stage.player.as_ref().is_some_and(|p| p.has_sound()) {
                let q = Rect::from_min_size(pos2(r.right() - 104.0, r.bottom() - 44.0), vec2(92.0, 32.0));
                let b = ui.put(q, Button::new(if self.stage.mute { "Sound off" } else { "Sound on" }));
                used |= b.contains_pointer();
                if b.clicked() { self.stage.mute = !self.stage.mute; }
            }
        }
        if let Some(q) = &self.stage.player { q.set_level(level); if q.paused() { p.circle_filled(r.center(), 32.0, Color32::from_black_alpha(170)); triangle(&p, r.center() + vec2(2.0, 0.0), 13.0, t.text); } }
        if resp.clicked() && !used && let Some(f) = film {
            if f.youtube { open(f.url.clone()); }
            else if let Some(q) = self.stage.player.as_mut().filter(|q| !q.failed) { let on = !q.paused(); q.pause(on); }
            else { self.stage.player = Some(Player::open(&ctx, &f.url, level)); }
        }
        if film.is_some() { resp.on_hover_cursor(CursorIcon::PointingHand); }

        // Six at a time, with the chosen one among them.
        ui.add_space(8.0);
        let (gap, show) = (8.0, 6.min(n));
        let tw = (w - gap * 5.0) / 6.0;
        let (s, _) = ui.allocate_exact_size(vec2(w, (tw * 9.0 / 16.0).round()), Sense::hover());
        let from = self.stage.at.saturating_sub(2).min(n - show);
        for k in 0..show {
            let j = from + k;
            let q = Rect::from_min_size(pos2(s.left() + k as f32 * (tw + gap), s.top()), vec2(tw, s.height()));
            let b = ui.interact(q, Id::unique(("thumb", j)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            b.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Picture {}", j + 1)));
            ui.painter().rect_filled(q, t.radius.min(6), t.card);
            let on = j == self.stage.at;
            let url = if j < i.films.len() { &i.films[j].small } else { &i.shots[j - i.films.len()].0 };
            if let Some(x) = self.pics.get(&ctx, url, 960) { fill(ui, &x, q, t.radius.min(6), if on || b.hovered() { Color32::WHITE } else { Color32::from_gray(150) }); }
            if j < i.films.len() { ui.painter().circle_filled(q.center(), 13.0, Color32::from_black_alpha(180)); triangle(ui.painter(), q.center() + vec2(1.0, 0.0), 5.5, t.text); }
            if on { ui.painter().rect_stroke(q, t.radius.min(6), Stroke::new(2.0, t.accent), StrokeKind::Inside); }
            if b.clicked() { self.stage.at = j; }
        }
    }

    /// Description, facts in a list, and the price.
    fn about(&mut self, ui: &mut Ui, t: &Skin, i: &Info, busy: bool) {
        t.title(ui, "About");
        ui.add_space(2.0);
        if i.about.is_empty() {
            t.dim(ui, if busy { "Looking it up" } else if self.cfg.art_web { "Nothing found for this name. A clearer name under Options may help." } else { "Turn on web artwork and game info in Settings to see more." });
        } else {
            // Enough to know what it is. The rest is one click away.
            let id = Id::unique(("more", &self.stage.game));
            let all = ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
            let long = i.about.chars().count() > 330;
            let text = if long && !all { let cut: String = i.about.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect(); format!("{}…", cut.rsplit_once(' ').map_or(cut.as_str(), |x| x.0).trim_end_matches([',', '.', ';'])) } else { i.about.clone() };
            ui.add(Label::new(RichText::new(text).size(15.5)).wrap());
            if long && ui.add(Label::new(RichText::new(if all { "Show less" } else { "Read more" }).size(14.0).color(t.accent)).selectable(false).sense(Sense::click())).on_hover_cursor(CursorIcon::PointingHand).clicked() { ui.data_mut(|d| d.insert_temp(id, !all)); }
        }
        ui.add_space(12.0);
        let some = |v: &Vec<String>, n: usize| v.iter().take(n).cloned().collect::<Vec<_>>().join(", ");
        let rows = [("Genre", some(&i.genres, 3)), ("Style", some(&i.style, 4)), ("Modes", some(&i.modes, 3)), ("Developer", some(&i.developers, 2)), ("Publisher", some(&i.publishers, 2)), ("Released", if i.released_at > 0 { date_text(i.released_at) } else { i.released.clone() })];
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 7.0;
            for (n, v) in rows.iter().filter(|r| !r.1.is_empty()) { ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(vec2(88.0, 18.0), Layout::left_to_right(Align::Min), |ui| { ui.set_min_width(88.0); ui.label(RichText::new(*n).size(14.5).color(t.dim)); });
                ui.add(Label::new(RichText::new(v).size(14.5)).wrap());
            }); }
        });
        if let Some(p) = &i.price {
            ui.add_space(16.0);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::hover());
            let fillc = if t.kind == ThemeKind::Glass { Color32::from_rgba_unmultiplied(90, 104, 150, 150) } else { t.card };
            ui.painter().rect(r, t.radius.min(12), fillc, Stroke::new(1.0, t.line), StrokeKind::Inside);
            ui.new_child(UiBuilder::new().max_rect(r.shrink2(vec2(16.0, 10.0))).layout(Layout::left_to_right(Align::Center))).scope(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new("On Steam now").size(13.0).color(t.dim));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 9.0;
                        ui.label(RichText::new(if p.free { "Free" } else { &p.now }).font(num(23.0)));
                        if p.off > 0 { ui.label(RichText::new(&p.was).size(14.0).strikethrough().color(t.dim)); ui.label(RichText::new(format!("-{}%", p.off)).font(bold(16.0)).color(score_color(100))); }
                    });
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| if t.primary(ui, if p.free { "Get it" } else { "Buy now" }).on_hover_text("Opens its Steam page").clicked() { open(format!("https://store.steampowered.com/app/{}", i.steam)); });
            });
        }
        if !i.from.is_empty() { ui.add_space(8.0); t.dim(ui, format!("Description from {}.", i.from)); }
    }

    fn sessions(&mut self, ui: &mut Ui, t: &Skin, d: &Data, g: &Game) {
        let h = self.shelf.history().clone();
        let mine = h.sessions(g);
        let clips = d.clips.iter().filter(|c| art::plain(&c.game) == art::plain(&g.name)).count();
        if mine.is_empty() && clips == 0 { return; }
        ui.add_space(24.0);
        t.title(ui, "Your sessions");
        ui.add_space(2.0);
        for p in mine.iter().take(6) {
            ui.horizontal(|ui| {
                cell(ui, 170.0, RichText::new(day_text(p.start)).font(bold(17.0)));
                cell(ui, 80.0, RichText::new(clock_text(p.start)).color(t.dim));
                cell(ui, 90.0, length_text(p.secs / 60));
                if let Some(r) = report(d, p) {
                    cell(ui, 90.0, RichText::new(if r.fps > 0.0 { format!("{:.0} FPS", r.fps) } else { String::new() }).color(t.dim));
                    if ui.button("Report").clicked() { self.report = Some(r.id.clone()); self.page = Page::Reports; }
                }
            });
        }
        if clips > 0 && ui.button(format!("Replays ({clips})")).clicked() { self.page = Page::Replays; }
    }
}

/// A report belongs to a session when both began in the same moment.
fn report<'a>(d: &'a Data, p: &crate::history::Played) -> Option<&'a crate::analysis::Report> { d.reports.iter().find(|r| !r.benchmark && local(&r.when).is_some_and(|w| (w - p.start).abs() <= 5)) }
