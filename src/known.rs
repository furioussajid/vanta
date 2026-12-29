//! What Vanta remembers about tuning a game: how much its settings really bring on this PC,
//! whether an update changed the settings file, and the setups the user saved.
use crate::{config, history, library::Game, trend, tune::{self, Change, Edit, Goal, Profile, Shot}};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    /// Version of Vanta that looked last. A newer one may know a changed file again.
    app: String,
    /// The game's program file, and a mark that changes when it is updated.
    pub exe: String, build: String,
    /// The settings that were found, and the form of the file.
    keys: Vec<(String, String, String)>, form: String,
    /// The update the user was told about.
    told: String,
    /// Measured gain as a share of the expected one.
    pub scale: f32, pub rounds: u32,
    /// A session and the settings it was played with. Ready-made setups are worked out from it.
    pub base: Option<Base>,
    /// The ready-made setups. Once worked out they stay, until the game is tested again.
    pub ready: Vec<Ready>, before: Option<Ready>,
    /// Settings when the running session began.
    start: Vec<(String, String)>,
}
/// One ready-made setup: id and value of each setting, and the FPS it should bring.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Ready { pub goal: Goal, pub at: Vec<(String, String)>, pub fps: f32, pub when: i64, /// Comes from the test in the game, not from an ordinary session.
    pub tested: bool }
/// Where each setting has to go. What the list does not name stays as it is.
pub fn places(p: &Profile, at: &[(String, String)]) -> Vec<usize> { p.ladders.iter().map(|l| at.iter().find(|a| a.0 == l.id).and_then(|a| l.steps.iter().position(|s| s.label == a.1)).unwrap_or(l.at)).collect() }
fn labels(p: &Profile, at: &[usize]) -> Vec<(String, String)> { p.ladders.iter().zip(at).filter(|(l, a)| l.sure || **a != l.at).map(|(l, &a)| (l.id.clone(), l.steps[a].label.clone())).collect() }
/// Speed of the game with known settings, given as id and value.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Base { pub shot: Shot, pub at: Vec<(String, String)>, pub when: i64 }
impl Base { pub fn places(&self, p: &Profile) -> Vec<usize> { places(p, &self.at) } }
impl Default for Known { fn default() -> Self { Self { app: String::new(), exe: String::new(), build: String::new(), keys: vec![], form: String::new(), told: String::new(), scale: 1.0, rounds: 0, base: None, ready: vec![], before: None, start: vec![] } } }

/// Result of looking at the settings file after an update.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Check { pub updated: bool, /// Settings that are gone from the file.
    pub lost: Vec<String>, /// Too much has changed to write to the file.
    pub stop: bool }
impl Check {
    pub fn text(&self) -> Option<String> {
        if self.stop { Some("The game was updated and its settings file looks different now. Vanta only lists settings and does not write to the file, until a Vanta update knows it again.".into()) }
        else if !self.lost.is_empty() { Some(format!("The game was updated. Its settings file no longer has: {}.", self.lost.join(", "))) } else { None }
    }
}

const FILE: &str = "known.json";
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub fn all() -> BTreeMap<String, Known> { config::load(FILE).unwrap_or_default() }
pub fn get(id: &str) -> Option<Known> { all().remove(id) }
fn change<R>(id: &str, f: impl FnOnce(&mut Known) -> R) -> R {
    let _one = ONE.lock();
    let mut a = all();
    let k = a.entry(id.into()).or_default();
    let old = k.clone();
    let r = f(k);
    if *k != old { let _ = config::save(FILE, &a); }
    r
}

/// Looks whether the settings file still has what Vanta knows. The bool says that this is news to the user.
pub fn check(id: &str, exe: &str, p: &Profile) -> (Check, bool) { let b = trend::build(exe); change(id, |k| judge(k, exe, &b, p)) }
fn judge(k: &mut Known, exe: &str, build: &str, p: &Profile) -> (Check, bool) {
    let app = env!("CARGO_PKG_VERSION");
    let lost: Vec<String> = k.keys.iter().filter(|(g, key, _)| p.doc.get(g, key).is_none()).map(|x| x.2.clone()).fold(vec![], |mut v, n| { if !v.contains(&n) { v.push(n); } v });
    let form = p.form();
    // The file differs between updates too, when the user deletes it, so only an update counts.
    let same = k.build.is_empty() || k.build == build || k.app != app || k.exe != exe;
    let stop = !same && (form != k.form || !lost.is_empty() && lost.len() * 3 >= k.keys.len());
    if same || !stop && lost.is_empty() {
        let updated = !same;
        (k.app, k.exe, k.build, k.keys, k.form) = (app.into(), exe.into(), build.into(), p.keys(), form);
        return (Check { updated, ..Default::default() }, updated);
    }
    let news = k.told != build;
    k.told = build.into();
    (Check { updated: true, lost, stop }, news)
}
/// The answer of the last look, without writing anything.
pub fn state(id: &str, p: &Profile) -> Check { match get(id) { Some(mut k) if !k.exe.is_empty() => { let (exe, b) = (k.exe.clone(), trend::build(&k.exe)); judge(&mut k, &exe, &b, p).0 } _ => Check::default() } }

/// Remembers how much a change really brought, so the next estimate is closer.
pub fn learn(id: &str, scale: f32) { change(id, |k| { k.scale = scale.clamp(0.3, 2.0); k.rounds += 1; }); }
pub fn scale(id: &str) -> Option<f32> { get(id).filter(|k| k.rounds > 0).map(|k| k.scale) }

fn told(p: &Profile) -> Vec<(String, String)> { p.ladders.iter().map(|l| (l.id.clone(), l.steps[l.at].label.clone())).collect() }
pub fn begin(id: &str, p: &Profile) { change(id, |k| k.start = told(p)); }
/// Keeps the speed of a session, if its settings stayed the same from start to end.
pub fn ended(id: &str, p: &Profile, shot: Shot) { change(id, |k| if std::mem::take(&mut k.start) == told(p) && shot.fps > 0.0 { k.base = Some(Base { shot, at: told(p), when: history::now() }); }); }
/// The best known session. Reports from before count, if the settings file has not changed since.
pub fn base(g: &Game, p: &Profile) -> Option<Base> {
    get(&g.id).and_then(|k| k.base).or_else(|| {
        let r = crate::analysis::load_reports().into_iter().find(|r| !r.benchmark && r.fps > 0.0 && r.secs >= 120.0 && r.game == g.name)?;
        let when = history::local(&r.when)?;
        // Many games write the file once more while they close.
        (tune::saved(&p.doc.path) <= when + r.secs as i64 + 120).then(|| Base { shot: Shot::from(&r), at: told(p), when })
    })
}

const GOALS: [Goal; 3] = [Goal::Screen, Goal::Speed, Goal::Looks];
fn work_out(k: &mut Known, p: &Profile, b: &Base, hz: f32, tested: bool, skip: impl Fn(&Known, Goal) -> bool) {
    let from = b.places(p);
    for g in GOALS {
        if skip(k, g) { continue; }
        let at = tune::ready(&p.ladders, Some((&b.shot, &from)), g.fps(hz, p.cap), Some(g), k.scale, None);
        let r = Ready { goal: g, at: labels(p, &at), fps: tune::expected(&p.ladders, &b.shot, &from, &at, k.scale), when: b.when, tested };
        k.ready.retain(|r| r.goal != g);
        k.ready.push(r);
    }
}
/// Works out the setups that are missing, if a session is known. Those that are there stay as they are.
pub fn fill(g: &Game, p: &Profile, hz: f32) {
    let Some(b) = base(g, p) else { return };
    change(&g.id, |k| { if k.base.is_none() { k.base = Some(b.clone()); } work_out(k, p, &b, hz, false, |k, g| k.ready.iter().any(|r| r.goal == g)); });
}
/// The test in the game chose these places for a goal. The other setups follow from the same measurement.
pub fn tested(id: &str, p: &Profile, shot: Shot, goal: Goal, at: &[usize], fps: f32, hz: f32) {
    change(id, |k| {
        let now = history::now();
        let b = Base { shot, at: told(p), when: now };
        k.base = Some(b.clone());
        // Should the new list turn out slower, what was measured just now is the better one.
        let here: Vec<usize> = p.ladders.iter().map(|l| l.at).collect();
        k.before = Some(Ready { goal, at: labels(p, &here), fps: shot.fps, when: now, tested: true });
        work_out(k, p, &b, hz, true, |_, g| g == goal);
        k.ready.retain(|r| r.goal != goal);
        k.ready.push(Ready { goal, at: labels(p, at), fps, when: now, tested: true });
    });
}
pub fn slower(id: &str) { change(id, |k| if let Some(b) = k.before.take() { k.ready.retain(|r| r.goal != b.goal); k.ready.push(b); }); }
/// The places a ready-made setup holds, if it was worked out.
pub fn ready(id: &str, goal: Goal) -> Option<Ready> { get(id)?.ready.into_iter().find(|r| r.goal == goal) }

// ---- setups ----------------------------------------------------------------
/// The graphics settings of a game under a name.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup { pub name: String, pub when: i64, pub shot: Option<Shot>, /// Id, name and value of each setting.
    pub values: Vec<(String, String, String)>, /// Group, key and value as the file has them, for files that list everything.
    pub raw: Vec<(String, String, String)>,
    /// Made by an AI, with its reasons by id, what to set in the game's own menu, and the pages it read.
    pub ai: bool, pub why: Vec<(String, String)>, pub tips: Vec<tune::Tip>, pub sources: Vec<(String, String)>,
    /// The FPS it aims for, 0 for none.
    pub fps: f32 }
/// The name of the setup an AI makes. Each game has one.
pub const AI: &str = "AI preset";
const SETUPS: &str = "setups.json";
pub fn setups(id: &str) -> Vec<Setup> { config::load::<BTreeMap<String, Vec<Setup>>>(SETUPS).unwrap_or_default().remove(id).unwrap_or_default() }
fn edit(id: &str, f: impl FnOnce(&mut Vec<Setup>)) -> Result<(), String> {
    let _one = ONE.lock();
    let mut a: BTreeMap<String, Vec<Setup>> = config::load(SETUPS).unwrap_or_default();
    f(a.entry(id.into()).or_default());
    a.retain(|_, v| !v.is_empty());
    config::save(SETUPS, &a).map_err(|e| format!("The setup could not be saved: {e}"))
}
/// Saves what the file says now. The same name is replaced.
pub fn save(id: &str, name: &str, p: &Profile, shot: Option<Shot>) -> Result<(), String> {
    let name: String = name.trim().chars().filter(|c| !c.is_control()).take(40).collect();
    if name.is_empty() { return Err("Give the setup a name.".into()); }
    let s = Setup { when: history::now(), shot, values: p.values(), raw: p.raw(), name, ..Default::default() };
    if s.values.is_empty() { return Err("The settings file says nothing Vanta can save.".into()); }
    put(id, s)
}
pub fn put(id: &str, s: Setup) -> Result<(), String> {
    edit(id, |v| match v.iter_mut().find(|x| x.name.eq_ignore_ascii_case(&s.name)) { Some(x) => *x = s, None => v.push(s) })
}
/// Values the user changed in an existing setup. What else it holds stays.
pub fn revise(id: &str, name: &str, values: &[(String, String)]) -> Result<(), String> {
    edit(id, |v| if let Some(s) = v.iter_mut().find(|s| s.name == name) { for x in &mut s.values { if let Some(n) = values.iter().find(|n| n.0 == x.0) { x.2 = n.1.clone(); } } })
}
pub fn delete(id: &str, name: &str) -> Result<(), String> { edit(id, |v| v.retain(|s| s.name != name)) }
impl Setup {
    /// Where each setting has to go. A value the game no longer has stays as it is.
    pub fn places(&self, p: &Profile) -> Vec<usize> { p.ladders.iter().map(|l| self.values.iter().find(|v| v.0 == l.id).and_then(|v| l.steps.iter().position(|s| s.label == v.2)).unwrap_or(l.at)).collect() }
    pub fn changes(&self, p: &Profile) -> Vec<Change> {
        let mut all: Vec<Change> = p.changes(&self.places(p), &BTreeMap::new()).into_iter().filter(|c| c.from != c.to && !c.edits.is_empty()).collect();
        // Settings without steps, such as one that was off when the setup was saved.
        let rest: Vec<Edit> = self.raw.iter().filter(|(g, k, _)| !all.iter().flat_map(|c| &c.edits).any(|e| e.group == *g && e.key == *k))
            .filter_map(|(g, k, v)| p.doc.get(g, k).filter(|now| now != v).map(|now| Edit { group: g.clone(), key: k.clone(), old: now.into(), new: v.clone() })).collect();
        if !rest.is_empty() { all.push(Change { name: "Other graphics settings".into(), from: format!("{} differ", rest.len()), to: "As saved".into(), edits: rest, ..Default::default() }); }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tune::sample_profile;
    #[test]
    fn an_update_that_changes_the_file_is_noticed() {
        let (a, b) = (sample_profile("Low", true), sample_profile("Low", false));
        let mut k = Known::default();
        assert_eq!(judge(&mut k, "g.exe", "1", &a), (Check::default(), false));
        // The same version: a missing line is the user's own doing.
        assert!(!judge(&mut k.clone(), "g.exe", "1", &b).0.updated);
        // An update that leaves the file alone is no problem.
        assert_eq!(judge(&mut k, "g.exe", "2", &a).0, Check { updated: true, ..Default::default() });
        let (c, news) = judge(&mut k, "g.exe", "3", &b);
        assert!(c.updated && news && c.lost == ["Particles"] && c.text().unwrap().contains("Particles"), "{c:?}");
        // Told once, but still known.
        assert!(!judge(&mut k, "g.exe", "3", &b).1 && judge(&mut k, "g.exe", "3", &b).0.lost.len() == 1);
        let mut k2 = Known { form: "other".into(), build: "1".into(), app: env!("CARGO_PKG_VERSION").into(), exe: "g.exe".into(), ..Default::default() };
        assert!(judge(&mut k2, "g.exe", "2", &a).0.stop);
    }
    #[test]
    fn ready_setups_stay_when_the_file_changes() {
        let (played, other) = (sample_profile("High", true), sample_profile("Ultra", true));
        let shot = Shot { fps: 70.0, low1: 56.0, cpu: 40.0, core: 60.0, gpu: Some(98.0), vram: Some(5.0), vram_total: Some(12.0) };
        let id = format!("Test:ready{}", std::process::id());
        let here: Vec<usize> = played.ladders.iter().map(|l| l.at).collect();
        let mut at = here.clone();
        at[0] -= 1;
        tested(&id, &played, shot, Goal::Screen, &at, 76.0, 74.0);
        let first = ready(&id, Goal::Screen).unwrap();
        assert!(first.tested && first.fps == 76.0 && places(&played, &first.at) == at && ready(&id, Goal::Speed).is_some());
        // Another setup was used in between: the tested one still means the same values.
        assert_eq!(places(&other, &first.at), at);
        let g = Game { id: id.clone(), name: "Zzz".into(), store: "Manual".into(), dir: String::new(), launch: String::new(), exe: String::new(), anti_cheat: false };
        fill(&g, &other, 74.0);
        ended(&id, &other, Shot { fps: 40.0, ..shot });
        assert_eq!(ready(&id, Goal::Screen).unwrap(), first);
        // The list made the game slower: back to what was measured.
        slower(&id);
        assert_eq!(places(&other, &ready(&id, Goal::Screen).unwrap().at), here);
        let mut a = all();
        a.remove(&id);
        config::save(FILE, &a).unwrap();
    }
    #[test]
    fn a_setup_leads_back_to_its_values() {
        let (low, high) = (sample_profile("Low", true), sample_profile("Ultra", true));
        let s = Setup { values: high.values(), raw: high.raw(), ..Default::default() };
        assert!(s.changes(&high).is_empty());
        let c = s.changes(&low);
        assert!(!c.is_empty() && c.iter().all(|c| c.to != c.from && !c.edits.is_empty()), "{c:?}");
        let mut d = low.doc.clone();
        for e in c.iter().flat_map(|c| &c.edits) { assert!(d.set(&e.group, &e.key, &e.new)); }
        assert!(s.changes(&crate::tune::sample_of(d)).is_empty());
    }
}
