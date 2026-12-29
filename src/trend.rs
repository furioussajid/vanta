//! The FPS of every session, kept small, and what changed on the PC in between.
use crate::{analysis::Report, config, history::{self, day_text}, library::{Game, same_game}, sensors, tune};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Point {
    pub id: String, pub name: String, pub at: i64, pub secs: u32, pub fps: f32, pub low1: f32,
    /// Graphics driver, and a mark that changes with every update of the game's program file.
    pub driver: String, pub build: String,
    /// When Vanta last changed the game's settings, 0 for never.
    pub tuned: i64,
}

const FILE: &str = "fps.json";
/// Some years of play in a file of a few hundred KB.
const MOST: usize = 2000;

pub fn all() -> Vec<Point> { config::load(FILE).unwrap_or_default() }
/// Oldest first.
pub fn of(all: &[Point], g: &Game) -> Vec<Point> { let mut v: Vec<Point> = all.iter().filter(|p| p.id == g.id || same_game(&p.name, &g.name)).cloned().collect(); v.sort_by_key(|p| p.at); v }

/// Size and date of the program file: a new version changes both.
pub fn build(exe: &str) -> String { fs::metadata(Path::new(exe)).map_or_else(|_| String::new(), |m| format!("{}-{}", m.len(), tune::saved(Path::new(exe)))) }

pub fn add(g: &Game, exe: &str, at: i64, r: &Report) {
    if r.fps <= 0.0 { return; }
    let mut v = all();
    let tuned = tune::records().get(&g.id).map_or(0, |r| r.when);
    v.push(Point { id: g.id.clone(), name: g.name.clone(), at, secs: r.secs as u32, fps: r.fps, low1: r.low1, driver: sensors::driver(), build: build(exe), tuned });
    if v.len() > MOST { v.drain(..v.len() - MOST); }
    let _ = config::save(FILE, &v);
}
/// First run: saved reports become the start.
pub fn begin(games: &[Game]) {
    if config::data_dir().join(FILE).exists() { return; }
    let mut v: Vec<Point> = crate::analysis::load_reports().into_iter().filter(|r| !r.benchmark && r.fps > 0.0)
        .filter_map(|r| Some(Point { id: games.iter().find(|g| g.name == r.game).map(|g| g.id.clone()).unwrap_or_default(), at: history::local(&r.when)?, secs: r.secs as u32, fps: r.fps, low1: r.low1, name: r.game, ..Default::default() })).collect();
    v.sort_by_key(|p| p.at);
    let _ = config::save(FILE, &v);
}

/// What was new in the second of two sessions. Unknown on either side is no change.
pub fn changed(a: &Point, b: &Point) -> Vec<&'static str> {
    let mut v = vec![];
    if !a.driver.is_empty() && !b.driver.is_empty() && a.driver != b.driver { v.push("graphics driver"); }
    if !a.build.is_empty() && !b.build.is_empty() && a.build != b.build { v.push("game update"); }
    // Sessions from old reports do not know this.
    if !a.build.is_empty() && b.tuned > a.tuned { v.push("tuning"); }
    v
}
/// Compares the sessions before and after the last change. Says nothing when there is too little to go by.
pub fn verdict(p: &[Point]) -> Option<(String, f32)> {
    let i = (1..p.len()).rev().find(|&i| !changed(&p[i - 1], &p[i]).is_empty())?;
    let (old, new) = (&p[i.saturating_sub(5)..i], &p[i..]);
    if old.len() < 2 || new.len() < 2 { return None; }
    // Long sessions say more than short ones.
    let mean = |v: &[Point]| { let w: f32 = v.iter().map(|p| p.secs.max(1) as f32).sum(); v.iter().map(|p| p.fps * p.secs.max(1) as f32).sum::<f32>() / w };
    let (a, b) = (mean(old), mean(new));
    let what = changed(&p[i - 1], &p[i]).join(" and ");
    let day = match day_text(p[i].at).as_str() { "Today" => "today".into(), "Yesterday" => "yesterday".into(), d if d.ends_with("ago") => d.to_string(), d => format!("on {d}") };
    let word = if b < a * 0.93 { "Slower" } else if b > a * 1.07 { "Faster" } else { "About the same" };
    Some((format!("{word} since the {what} {day}: {b:.0} FPS, before {a:.0}."), b / a - 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(at: i64, fps: f32, driver: &str, build: &str) -> Point { Point { at, fps, secs: 600, driver: driver.into(), build: build.into(), ..Default::default() } }
    #[test]
    fn a_change_is_named_and_measured() {
        let v = [p(1, 60.0, "1", "a"), p(2, 62.0, "1", "a"), p(3, 50.0, "2", "a"), p(4, 48.0, "2", "a")];
        let (s, k) = verdict(&v).unwrap();
        assert!(s.starts_with("Slower since the graphics driver") && s.ends_with("49 FPS, before 61.") && k < -0.15, "{s}");
        assert!(verdict(&v[..3]).is_none() && verdict(&v[..2]).is_none() && verdict(&[]).is_none());
        // Old sessions without a driver or a version prove nothing.
        assert!(verdict(&[p(1, 60.0, "", ""), p(2, 60.0, "", ""), p(3, 40.0, "2", "b"), p(4, 40.0, "2", "b")]).is_none());
        assert_eq!(changed(&p(1, 1.0, "1", "a"), &Point { tuned: 9, ..p(2, 1.0, "2", "b") }), ["graphics driver", "game update", "tuning"]);
    }
}
