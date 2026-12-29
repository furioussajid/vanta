//! Learns what each graphics setting really costs on this PC. Whenever the game saves one changed setting,
//! the frames just before and just after are compared. The user changes settings, Vanta only watches the file.
//! This happens only in the guided test: at other times the user may leave the menu at once, and a menu cannot be compared with play.
use crate::{core::Core, history, known, library::Game, tune::{self, Found, Kind, Profile}, tuner::{Stage, Tuning}, win};
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, VecDeque}, path::PathBuf, sync::{Arc, atomic::Ordering::Relaxed}, time::{Duration, Instant, SystemTime}};

/// What the card asks for right now.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Trial { pub place: String, pub from: String, pub to: String, pub n: usize, pub of: usize, /// The change was seen and is being measured.
    pub seen: bool }

type Others = BTreeMap<(String, String), String>;
/// One look at the settings file.
struct Look { places: Vec<(String, usize)>, others: Others }
impl Look { fn new(p: &Profile) -> Self { Self { places: p.places(), others: p.others().into_iter().map(|x| ((x.0, x.1), x.2)).collect() } } }

pub struct Learner {
    game: Game, exe: String, file: PathBuf, saved: Option<SystemTime>, look: Look,
    /// Frames of the last half minute, while the game was in front.
    ms: VecDeque<(Instant, f32)>,
    /// When the settings changed, and what the file said before.
    since: Option<(Instant, Look)>, tries: u8,
    /// Settings still to try, with the place each should go to.
    todo: VecDeque<(String, usize)>, of: usize, done: usize, /// Where the setting on the card stood when it was asked for.
    came: usize,
}
impl Learner {
    /// A change that could not be measured. Going back over it shows the same cost, so that is asked for next.
    fn turn(&mut self) {
        self.since = None;
        if let Some(t) = self.todo.front_mut() && self.look.places.contains(t) { std::mem::swap(&mut t.1, &mut self.came); }
    }
}

/// Seconds a new setting gets to settle, and seconds of play on each side.
const SETTLE: f32 = 2.5;
const SPAN: f32 = 6.0;
/// Less than this is noise.
const NOISE: f32 = 0.008;
fn span() -> f32 { SPAN * crate::tuner::pace().max(0.4) }
fn settle() -> f32 { SETTLE * crate::tuner::pace().max(0.4) }

/// Average frame time of a stretch, without its few hitches, and how much it moved from part to part.
fn steady(ms: &[f32]) -> Option<(f32, f32)> {
    if ms.len() < 30 { return None; }
    let mean = |v: &[f32]| { let mut v = v.to_vec(); v.sort_by(f32::total_cmp); let n = (v.len() * 97 / 100).max(1); v[..n].iter().sum::<f32>() / n as f32 };
    let parts: Vec<f32> = ms.chunks(ms.len().div_ceil(5)).map(mean).collect();
    let all = mean(ms);
    Some((all, (parts.iter().copied().fold(0.0, f32::max) - parts.iter().copied().fold(f32::MAX, f32::min)) / all))
}

fn stamp(f: &std::path::Path) -> Option<SystemTime> { std::fs::metadata(f).and_then(|m| m.modified()).ok() }

/// The settings most worth a try: heavy by reputation and not measured yet.
fn choose(p: &Profile, max: usize) -> VecDeque<(String, usize)> {
    let mut v: Vec<(f32, String, usize)> = p.ladders.iter().filter(|l| l.sure && !l.measured() && !matches!(l.kind, Kind::Textures | Kind::Model) && l.id != tune::RECONSTRUCTION).map(|l| {
        let low = l.lowest();
        // What the full resolution costs decides whether upscaling is needed at all.
        let to = if l.kind == Kind::Upscale && l.at + 1 < l.steps.len() { l.steps.len() - 1 } else if l.at >= low + 2 { l.at - 2 } else if l.at > low { l.at - 1 } else { (l.at + 2).min(l.steps.len() - 1) };
        (l.weight() + (l.kind == Kind::Upscale) as u8 as f32, l.id.clone(), to)
    }).collect();
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut all: VecDeque<_> = v.into_iter().take(max).map(|x| (x.1, x.2)).collect();
    // From the full resolution down to the lowest shows what the levels in between cost.
    if let Some(i) = p.ladders.iter().find(|l| l.kind == Kind::Upscale).and_then(|l| all.iter().position(|t| t.0 == l.id && t.1 > l.lowest())) { let t = (all[i].0.clone(), 0); all.insert(i + 1, t); }
    all
}

impl Core {
    /// Begins to watch the settings file of the running game.
    fn learn_watch(&self, g: &Game, exe: &str, p: &Profile) {
        *self.learner.lock().unwrap() = Some(Learner { game: g.clone(), exe: exe.into(), file: p.doc.path.clone(), saved: stamp(&p.doc.path), look: Look::new(p), ms: VecDeque::new(), since: None, tries: 0, todo: VecDeque::new(), of: 0, done: 0, came: 0 });
    }
    pub fn learn_over(&self) { *self.learner.lock().unwrap() = None; }

    /// The key and the button: starts the guided test, or passes over the setting that is asked for.
    pub fn tune_learn(self: &Arc<Self>) -> Result<(), String> {
        let stage = self.live.read().unwrap().tune.stage;
        if stage == Stage::Learn {
            if let Some(l) = self.learner.lock().unwrap().as_mut() { l.todo.pop_front(); l.done += 1; l.since = None; }
            self.learn_next();
            return Ok(());
        }
        if stage.busy() { return Err("Tuning is already busy.".into()); }
        let name = self.live.read().unwrap().game.clone().ok_or("Start the game first and go to a place with a lot to draw.")?;
        let g = self.games.read().unwrap().iter().find(|g| g.name == name).cloned().ok_or("This game is not on the Games page.")?;
        let exe = self.running(&g).and_then(win::process_path).unwrap_or(g.exe.clone());
        let p = self.settings_of(&g, &exe).ok_or("Vanta cannot read this game's settings file, so it cannot see what you change.")?;
        if !self.learner.lock().unwrap().as_ref().is_some_and(|l| l.game.id == g.id) { self.learn_watch(&g, &exe, &p); }
        let todo = choose(&p, 8);
        if let Some(l) = self.learner.lock().unwrap().as_mut() { (l.of, l.done, l.since, l.tries) = (todo.len(), 0, None, 0); l.todo = todo; }
        {
            let t = &mut self.live.write().unwrap().tune;
            if t.game_id != g.id { *t = Tuning { game_id: g.id.clone(), game: g.name.clone(), rev: t.rev, ..Default::default() }; }
            t.stage = Stage::Learn;
            t.note.clear();
        }
        self.learn_next();
        Ok(())
    }

    /// Puts the next setting on the card, or ends the test.
    fn learn_next(self: &Arc<Self>) {
        let next = {
            let mut l = self.learner.lock().unwrap();
            let Some(l) = l.as_mut() else { return };
            let p = self.settings_of(&l.game, &l.exe);
            loop {
                let Some((id, to)) = l.todo.front().cloned() else { break None };
                // Already there, or gone from the file: nothing to try.
                match p.as_ref().and_then(|p| p.ladders.iter().find(|x| x.id == id)) {
                    Some(x) if x.at != to => { l.came = x.at; break Some(Trial { place: x.place(), from: x.steps[x.at].label.clone(), to: x.steps[to].label.clone(), n: l.done + 1, of: l.of, seen: false }) }
                    _ => { l.todo.pop_front(); l.done += 1; }
                }
            }
        };
        match next { Some(t) => self.live.write().unwrap().tune.trial = t, None => self.learn_end() }
    }

    /// The costs are known. With a measured session the list is made at once, otherwise that comes next.
    pub fn learn_end(self: &Arc<Self>) {
        let (exe, g) = { let l = self.learner.lock().unwrap(); let Some(l) = l.as_ref() else { return }; (l.exe.clone(), l.game.clone()) };
        // Watching costs a little work each second, so it ends with the test.
        self.learn_over();
        self.live.write().unwrap().tune.trial = Trial::default();
        if !self.plan_learned(&g, &exe) {
            let mut l = self.live.write().unwrap();
            l.tune.stage = Stage::Done;
            l.tune.rev += 1;
            l.tune.note = "Vanta now knows what these settings cost here. Next, measure while you move through the game.".into();
        }
    }

    pub fn learn_frames(&self, ms: &[f32]) {
        let mut l = self.learner.lock().unwrap();
        let Some(l) = l.as_mut() else { return };
        let now = Instant::now();
        l.ms.extend(ms.iter().filter(|m| (0.05..250.0).contains(*m)).map(|&m| (now, m)));
        while l.ms.front().is_some_and(|x| now - x.0 > Duration::from_secs(30)) { l.ms.pop_front(); }
    }

    /// Looks at the file about once a second.
    pub fn learn_tick(self: &Arc<Self>) {
        if self.live.read().unwrap().tune.stage != Stage::Learn { if self.learner.lock().unwrap().is_some() { self.learn_over(); } return; }
        let mut over = false;
        let mut say = None;
        {
            let mut guard = self.learner.lock().unwrap();
            let Some(l) = guard.as_mut() else { return };
            // Another window in front slows the game down, so a pair that is cut by it does not count.
            if !self.game_front.load(Relaxed) { l.ms.clear(); if l.since.is_some() { l.turn(); say = Some("The game was not in front, so that did not count.".to_string()); over = true; } }
            let now = stamp(&l.file);
            let age = now.and_then(|t| SystemTime::now().duration_since(t).ok()).unwrap_or_default();
            if now != l.saved && age > Duration::from_millis(400) {
                l.saved = now;
                if let Some(p) = self.settings_of(&l.game, &l.exe) {
                    let new = Look::new(&p);
                    let old = std::mem::replace(&mut l.look, new);
                    if differs(&old, &l.look) {
                        l.tries = 0;
                        // Changed again before the last one was measured: only the pair as a whole would be known.
                        if l.since.is_some() || !self.game_front.load(Relaxed) { l.turn(); say = Some("That was too soon after the last change, so it did not count.".into()); over = true; }
                        else { l.since = Instant::now().checked_sub(age).map(|t| (t, old)); self.live.write().unwrap().tune.trial.seen = l.since.is_some(); }
                    }
                }
            }
            if let Some((t, _)) = &l.since && t.elapsed().as_secs_f32() > settle() + span() * (1.0 + l.tries as f32) {
                let part = |from: f32, to: f32| l.ms.iter().filter(|x| { let d = if x.0 >= *t { (x.0 - *t).as_secs_f32() } else { -(*t - x.0).as_secs_f32() }; d >= from && d < to }).map(|x| x.1).collect::<Vec<_>>();
                let start = settle() + span() * l.tries as f32;
                let (a, b) = (steady(&part(-0.4 - span(), -0.4)), steady(&part(start, start + span())));
                let still = 0.12;
                match (a, b) {
                    (Some(a), Some(b)) if a.1 < still && b.1 < still => {
                        let (_, old) = l.since.take().unwrap();
                        say = self.learned(l, &old, a.0, b.0);
                        over = true;
                    }
                    (Some(a), _) if a.1 < still && l.tries < 2 => l.tries += 1,
                    _ => { l.turn(); say = Some("The picture moved too much, so that did not count. Stay in the menu.".into()); over = true; }
                }
            }
        }
        if let Some(s) = say { let mut l = self.live.write().unwrap(); l.tune.note = s; l.tune.trial.seen = false; }
        if over { self.learn_next(); }
    }

    /// Files the cost of the one setting that differs. `a` and `b` are frame times before and after.
    fn learned(&self, l: &mut Learner, old: &Look, a: f32, b: f32) -> Option<String> {
        let p = self.settings_of(&l.game, &l.exe)?;
        let id = l.game.id.clone();
        let moved: Vec<(usize, usize)> = p.ladders.iter().enumerate().filter_map(|(i, x)| old.places.iter().find(|o| o.0 == x.id).filter(|o| o.1 != x.at).map(|o| (i, o.1))).collect();
        let other: Vec<((String, String), String, String)> = keys(old, &l.look).into_iter().filter_map(|k| { let (x, y) = (old.others.get(&k).cloned().unwrap_or_default(), l.look.others.get(&k).cloned().unwrap_or_default()); (x != y).then_some((k, x, y)) }).collect();
        let share = |fast: f32, slow: f32| { let s = 1.0 - fast / slow; if s < NOISE { 0.0 } else { s } };
        let (name, c) = match (&moved[..], &other[..]) {
            ([(i, was)], []) => {
                let x = &p.ladders[*i];
                let c = if x.at < *was { share(b, a) } else { share(a, b) };
                known::cost(&id, &x.id, &x.split(x.at.min(*was), x.at.max(*was), c));
                if l.todo.front().is_some_and(|t| t.0 == x.id) { l.todo.pop_front(); l.done += 1; }
                (x.name.clone(), c)
            }
            ([], [((g, k), x, y)]) => {
                // Whichever value is slower counts as the prettier one. With no difference the setting is left alone.
                let c = share(a.min(b), a.max(b));
                let (low, high) = if a > b { (y, x) } else { (x, y) };
                if c > 0.0 { known::find(&id, Found { group: g.clone(), key: k.clone(), low: low.clone(), high: high.clone(), cost: c });
                    // The measurement in play was still made with the old value.
                    if let Some(j) = self.job.lock().unwrap().as_mut().filter(|j| j.game.id == id && !j.places.iter().any(|p| p.0 == *k)) { j.places.push((k.clone(), (x == high) as usize)); }
                    if let Some(p) = self.settings_of(&l.game, &l.exe) { l.look = Look::new(&p); } }
                (tune::key_name(k), c)
            }
            _ => { l.turn(); return Some("Several settings changed at once, so that did not count. Apply them one by one.".into()); }
        };
        let fps = 1000.0 / a.max(b);
        tune::diary(&format!("{}: {name} costs {:.1}% of a frame ({a:.2} ms, then {b:.2} ms), {}", l.game.name, c * 100.0, history::clock_text(history::now())));
        self.live.write().unwrap().tune.rev += 1;
        Some(if c == 0.0 { format!("{name}: free here.") } else { format!("{name}: about {:.0} FPS here.", (fps / (1.0 - c) - fps).max(1.0)) })
    }
}

fn keys(a: &Look, b: &Look) -> std::collections::BTreeSet<(String, String)> { a.others.keys().chain(b.others.keys()).cloned().collect() }
fn differs(a: &Look, b: &Look) -> bool { a.places != b.places || a.others != b.others }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hitches_do_not_hide_a_steady_picture() {
        let mut v = vec![14.0; 400];
        for i in [40, 150, 333] { v[i] = 90.0; }
        let (ms, moved) = steady(&v).unwrap();
        assert!((ms - 14.0).abs() < 0.05 && moved < 0.05, "{ms} {moved}");
        let walk: Vec<f32> = (0..400).map(|i| if i < 200 { 12.0 } else { 16.0 }).collect();
        assert!(steady(&walk).unwrap().1 > 0.2 && steady(&v[..10]).is_none());
    }
}
