//! Working the window with a controller. The marking jumps to the nearest thing in that direction.
use super::{App, Data, NAV, Page, look::*};
use crate::{core::Cmd, pad::{self, Buzz, Held}};
use egui::*;
use std::{sync::{Arc, Mutex, atomic::{AtomicBool, Ordering::Relaxed}}, thread, time::{Duration, Instant}};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act { Go(i8, i8), Press, Back, Tab(i8), Sub(i8), Gaming, Scroll(f32) }

#[derive(Default)]
pub struct Pad {
    acts: Arc<Mutex<Vec<Act>>>, listen: Arc<AtomicBool>, started: bool,
    /// The controller was used last, so the marking and the button help show.
    pub on: bool,
    /// How many things of the main layer belong to the top bar. Those have buttons of their own.
    first: usize,
    /// Mark the first thing of the page as soon as it is there.
    fresh: u8,
    follow: bool, scroll: f32,
}

/// Turns held buttons into single steps. A held direction repeats.
#[derive(Default)]
struct Steps { was: Held, dir: (i8, i8), next: Option<Instant> }
impl Steps {
    fn take(&mut self, h: Held, now: Instant) -> Vec<Act> {
        let mut out = vec![];
        let hit = |b: u16| h.buttons & b != 0 && self.was.buttons & b == 0;
        for (b, a) in [(pad::A, Act::Press), (pad::B, Act::Back), (pad::Y, Act::Gaming), (pad::LB, Act::Tab(-1)), (pad::RB, Act::Tab(1))] { if hit(b) { out.push(a); } }
        if h.triggers.0 && !self.was.triggers.0 { out.push(Act::Sub(-1)); }
        if h.triggers.1 && !self.was.triggers.1 { out.push(Act::Sub(1)); }
        let held = |b: u16| (h.buttons & b != 0) as i8;
        let mut d = (held(pad::RIGHT) - held(pad::LEFT), held(pad::DOWN) - held(pad::UP));
        // The stick counts when pushed well to one side, and never diagonally.
        if d == (0, 0) && h.left.0.abs().max(h.left.1.abs()) > 0.45 { d = if h.left.0.abs() > h.left.1.abs() { (h.left.0.signum() as i8, 0) } else { (0, h.left.1.signum() as i8) }; }
        if d != (0, 0) && d.0 != 0 && d.1 != 0 { d.0 = 0; }
        if d == (0, 0) { self.next = None; }
        else if d != self.dir || self.next.is_none() { out.push(Act::Go(d.0, d.1)); self.next = Some(now + Duration::from_millis(380)); }
        else if self.next.is_some_and(|n| now >= n) { out.push(Act::Go(d.0, d.1)); self.next = Some(now + Duration::from_millis(105)); }
        if h.scroll != 0.0 { out.push(Act::Scroll(h.scroll)); }
        (self.dir, self.was) = (d, h);
        out
    }
}

fn listen(ctx: Context, acts: Arc<Mutex<Vec<Act>>>, on: Arc<AtomicBool>) {
    let (mut all, mut looked, mut s, mut away) = (vec![], None::<Instant>, Steps::default(), true);
    loop {
        if !on.load(Relaxed) { away = true; thread::sleep(Duration::from_millis(200)); continue; }
        if all.is_empty() && looked.is_none_or(|l| l.elapsed().as_secs() >= 2) { (all, looked) = (pad::connected(), Some(Instant::now())); }
        let Some(h) = (!all.is_empty()).then(|| pad::read(&all)).flatten() else { all.clear(); thread::sleep(Duration::from_millis(250)); continue };
        // A button that was already held when the window came to the front does nothing.
        if away { away = false; s = Steps { was: h, ..Default::default() }; }
        let new = s.take(h, Instant::now());
        if !new.is_empty() { acts.lock().unwrap().extend(new); ctx.request_repaint(); }
        thread::sleep(Duration::from_millis(if h == Held::default() { 16 } else { 8 }));
    }
}

/// Picks the nearest rectangle in a direction. Things in the same row or column win over nearer ones beside it.
fn nearest(from: Rect, all: &[(Id, Rect)], d: (i8, i8)) -> Option<Id> {
    let cost = |r: Rect| -> Option<f32> {
        let (a, b) = if d.0 != 0 { ((from.x_range(), r.x_range()), (from.y_range(), r.y_range())) } else { ((from.y_range(), r.y_range()), (from.x_range(), r.x_range())) };
        let sign = (d.0 + d.1) as f32;
        let ahead = (a.1.center() - a.0.center()) * sign;
        let gap = if sign > 0.0 { a.1.min - a.0.max } else { a.0.min - a.1.max };
        if r == from { return None; }
        // Right goes to the buttons inside a wide row, and left comes back to the row.
        if d.0 > 0 && from.contains_rect(r) { return Some(r.left() - from.left()); }
        if d.0 < 0 && r.contains_rect(from) && r.height() < 320.0 { return Some(900.0); }
        // Otherwise something that lies around or inside this one is not ahead of it.
        if ahead < 4.0 || gap < -0.5 * a.0.span().min(a.1.span()) { return None; }
        let beside = (b.0.min.max(b.1.min) - b.0.max.min(b.1.max)).max(0.0);
        Some(gap.max(0.0) + beside * if d.0 != 0 { 6.0 } else { 1.5 } + (b.0.center() - b.1.center()).abs() * 0.12)
    };
    all.iter().filter_map(|(i, r)| Some((*i, cost(*r)?))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0)
}

impl App {
    fn tick(&self, b: Buzz) { pad::buzz(b, self.cfg.buzz()); }

    /// What the controller did since the last picture. Comes before the pages are drawn.
    pub fn pad_input(&mut self, ctx: &Context, d: &Data) {
        let front = ctx.input(|i| i.focused) || std::env::var_os("VANTA_SNAP").is_some();
        self.pad.listen.store(self.cfg.pad && front && !self.hidden.load(Relaxed), Relaxed);
        if self.cfg.pad && !self.pad.started { self.pad.started = true; let (c, a, l) = (ctx.clone(), self.pad.acts.clone(), self.pad.listen.clone()); thread::spawn(move || listen(c, a, l)); }
        if ctx.input(|i| i.pointer.is_moving() || i.events.iter().any(|e| matches!(e, Event::Key { .. }))) { self.pad.on = false; }
        let acts = std::mem::take(&mut *self.pad.acts.lock().unwrap());
        for a in acts {
            if !self.pad.on { self.pad.on = true; if ctx.memory(|m| m.focused()).is_none() { self.pad.fresh = 3; } }
            let key = |k| ctx.input_mut(|i| for pressed in [true, false] { i.events.push(Event::Key { key: k, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }); });
            match a {
                Act::Scroll(v) => self.pad.scroll -= v * 26.0,
                Act::Press => if ctx.memory(|m| m.focused()).is_some() { self.tick(Buzz::Press); key(Key::Enter); },
                Act::Gaming => self.flip_gaming(d.live.gaming),
                Act::Back => { self.tick(Buzz::Press); if Popup::is_any_open(ctx) { Popup::close_all(ctx); } else { self.step_back(); } }
                Act::Tab(n) => {
                    let i = NAV.iter().position(|x| x.1.iter().any(|p| p.0 == self.page)).unwrap_or(0) as i8;
                    self.turn_to(NAV[(i + n).rem_euclid(NAV.len() as i8) as usize].1[0].0);
                }
                Act::Sub(n) => {
                    let sub = NAV.iter().find(|x| x.1.iter().any(|p| p.0 == self.page)).unwrap().1;
                    let i = sub.iter().position(|p| p.0 == self.page).unwrap() as i8;
                    if sub.len() > 1 { self.turn_to(sub[(i + n).rem_euclid(sub.len() as i8) as usize].0); }
                }
                Act::Go(x, y) => {
                    let now = ctx.memory(|m| m.focused());
                    // A slider is moved with left and right.
                    let slides = x != 0 && now.is_some_and(|id| ctx.viewport(|v| v.prev_pass.widgets.info(id).is_some_and(|i| i.role == Role::Slider)));
                    if slides { key(if x > 0 { Key::ArrowRight } else { Key::ArrowLeft }); self.tick(Buzz::Move); continue; }
                    let all = self.marks(ctx);
                    let next = match now.and_then(|id| all.iter().find(|m| m.0 == id)) {
                        Some((id, r)) => { let rest: Vec<_> = all.iter().filter(|m| m.0 != *id).copied().collect(); nearest(*r, &rest, (x, y)) }
                        None => { self.pad.fresh = 3; None }
                    };
                    if let Some(id) = next { ctx.memory_mut(|m| m.request_focus(id)); self.pad.follow = true; self.tick(Buzz::Move); }
                }
            }
        }
        if self.pad.fresh > 0 && self.pad.on {
            self.pad.fresh -= 1;
            ctx.request_repaint();
            // By then the page of the last picture is the one on screen.
            if self.pad.fresh == 0 {
                let id = if self.page == Page::Play { Some(Id::unique("dial")) } else { self.marks(ctx).iter().min_by(|a, b| (a.1.top() + a.1.left() * 0.2).total_cmp(&(b.1.top() + b.1.left() * 0.2))).map(|m| m.0) };
                if let Some(id) = id { ctx.memory_mut(|m| m.request_focus(id)); self.pad.follow = true; }
            }
        }
    }
    fn turn_to(&mut self, p: Page) { self.tick(Buzz::Page); self.leave_game(); self.page = p; self.pad.fresh = 3; }
    fn step_back(&mut self) {
        self.pad.fresh = 3;
        if self.picker.take().is_some() || self.options.take().is_some() || self.open.take().is_some() || self.report.take().is_some() { return; }
        let sub = NAV.iter().find(|x| x.1.iter().any(|p| p.0 == self.page)).unwrap().1;
        self.page = if self.page == sub[0].0 { Page::Play } else { sub[0].0 };
    }
    /// Everything on the page that can be pressed, also just outside the visible part.
    fn marks(&self, ctx: &Context) -> Vec<(Id, Rect)> {
        let popup = Popup::is_any_open(ctx);
        let main = LayerId::background();
        ctx.viewport(|v| v.prev_pass.widgets.layers().filter(|(l, _)| if popup { l.order == Order::Foreground } else { **l == main })
            .flat_map(|(l, w)| w.iter().skip(if *l == main { self.pad.first } else { 0 }))
            .filter(|w| w.enabled && w.sense.is_focusable() && w.rect.width() > 6.0 && w.rect.height() > 6.0).map(|w| (w.id, w.rect)).collect())
    }
    /// Called where the top bar ends and the page begins.
    pub fn pad_page(&mut self, ui: &Ui) { let l = ui.layer_id(); self.pad.first = ui.ctx().viewport(|v| v.this_pass.widgets.get_layer(l).count()); }
    /// Called at the end of the page, inside its scroll area.
    pub fn pad_scroll(&mut self, ui: &mut Ui) {
        if self.pad.scroll != 0.0 { ui.scroll_with_delta_animation(vec2(0.0, std::mem::take(&mut self.pad.scroll)), style::ScrollAnimation::none()); }
        if std::mem::take(&mut self.pad.follow) && let Some(r) = ui.memory(|m| m.focused()).and_then(|id| ui.ctx().read_response(id)) { ui.scroll_to_rect(r.rect.expand2(vec2(0.0, 70.0)), None); }
    }
    /// The marking around what is chosen, and what the buttons do. Only while a controller is in use.
    pub fn pad_marks(&mut self, ctx: &Context, t: &Skin) {
        if !self.pad.on { return; }
        let screen = ctx.content_rect();
        if let Some(r) = ctx.memory(|m| m.focused()).and_then(|id| ctx.read_response(id)) {
            // Tiles, pictures and switches light up by themselves. A second outline around theirs looks broken.
            let own = ctx.data(|d| d.get_temp::<Id>(Id::unique("own mark"))) == Some(r.id);
            let r = r.rect;
            let area = if self.page == Page::Play { screen } else { screen.with_min_y(112.0) };
            // One outline, right on the edge of a button and a little away from small things like links.
            let (r, rad) = if r.height() < 24.0 { (r.expand(4.0), 7) } else if r.width() < 30.0 { (r, 13) } else { (r, 10) };
            if !own && r.height() < 80.0 { ctx.layer_painter(LayerId::new(Order::Foreground, Id::unique("pad ring"))).with_clip_rect(area).rect_stroke(r, t.radius.min(rad), Stroke::new(2.0, t.accent), StrokeKind::Inside); }
        }
        let p = ctx.layer_painter(LayerId::new(Order::Foreground, Id::unique("pad help")));
        let all = [("A", "Choose"), ("B", "Back"), ("LB RB", "Pages"), ("LT RT", "Sections"), ("Y", "Gaming mode")];
        let gal: Vec<_> = all.iter().map(|(k, w)| (p.layout_no_wrap(k.to_string(), bold(14.0), t.accent), p.layout_no_wrap(w.to_string(), FontId::proportional(13.5), t.dim))).collect();
        let wide: f32 = gal.iter().map(|(a, b)| a.size().x + b.size().x + 26.0).sum::<f32>() - 18.0;
        let c = pos2(screen.center().x, screen.bottom() - 22.0);
        p.rect_filled(Rect::from_center_size(c, vec2(wide + 32.0, 32.0)), t.radius.min(16), t.bg);
        let mut x = c.x - wide / 2.0;
        for (a, b) in gal {
            let (aw, bw) = (a.size().x, b.size().x);
            p.galley(pos2(x, c.y - a.size().y / 2.0), a, t.accent);
            p.galley(pos2(x + aw + 8.0, c.y - b.size().y / 2.0), b, t.dim);
            x += aw + bw + 26.0;
        }
    }
    /// From the big button or the controller.
    pub fn flip_gaming(&mut self, on: bool) {
        let (level, buzz) = (self.cfg.level(), self.cfg.buzz());
        if self.fx.lit() || on { self.fx.cool(level, buzz); self.cmd(Cmd::Gaming { on: false }); } else { self.fx.ignite(level, buzz); self.cmd(Cmd::Gaming { on: true }); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn held_directions_repeat_and_buttons_do_not() {
        let (mut s, t) = (Steps::default(), Instant::now());
        let at = |ms| t + Duration::from_millis(ms);
        let h = Held { buttons: pad::DOWN | pad::A, ..Default::default() };
        assert_eq!(s.take(h, at(0)), [Act::Press, Act::Go(0, 1)]);
        assert!(s.take(h, at(200)).is_empty());
        assert_eq!(s.take(h, at(400)), [Act::Go(0, 1)]);
        assert!(s.take(h, at(450)).is_empty());
        assert!(s.take(Held::default(), at(460)).is_empty());
        assert_eq!(s.take(Held { left: (0.9, 0.5), ..Default::default() }, at(470)), [Act::Go(1, 0)]);
    }
    #[test]
    fn the_marking_goes_to_the_nearest_in_that_direction() {
        let r = |x: f32, y: f32| Rect::from_min_size(pos2(x, y), vec2(90.0, 40.0));
        let id = |n: i32| Id::unique(n);
        let all = [(id(1), r(100.0, 0.0)), (id(2), r(0.0, 60.0)), (id(3), r(100.0, 60.0)), (id(4), r(300.0, 10.0)), (id(5), Rect::from_min_size(pos2(-10.0, -10.0), vec2(500.0, 300.0)))];
        assert_eq!(nearest(r(0.0, 0.0), &all, (1, 0)), Some(id(1)));
        assert_eq!(nearest(r(0.0, 0.0), &all, (0, 1)), Some(id(2)));
        assert_eq!(nearest(r(100.0, 0.0), &all, (1, 0)), Some(id(4)));
        assert_eq!(nearest(r(0.0, 0.0), &all, (0, -1)), None);
        let row = [(id(1), Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 66.0))), (id(2), r(600.0, 10.0)), (id(3), r(700.0, 10.0)), (id(4), Rect::from_min_size(pos2(0.0, 75.0), vec2(900.0, 66.0)))];
        let go = |i: usize, d| { let rest: Vec<_> = row.iter().filter(|x| x.0 != row[i].0).copied().collect(); nearest(row[i].1, &rest, d) };
        assert_eq!((go(0, (1, 0)), go(1, (1, 0)), go(2, (-1, 0)), go(1, (-1, 0)), go(1, (0, 1)), go(0, (0, 1))), (Some(id(2)), Some(id(3)), Some(id(2)), Some(id(1)), Some(id(4)), Some(id(4))));
    }
}
