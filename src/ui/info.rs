//! Short facts about a game from Steam's store, or a line from Wikipedia for games Steam does not sell.
//! Only the game's name or store number is sent. Answers are kept for a month.
use super::art::{self, encode, json};
use crate::{config, history::now, library::Game};
use egui::Context;
use serde::{Deserialize, Serialize};
use std::{collections::{HashMap, hash_map::DefaultHasher}, hash::{Hash, Hasher}, sync::mpsc, thread};

#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Info { pub about: String, pub genres: Vec<String>, pub developers: Vec<String>, pub publishers: Vec<String>, pub released: String, pub score: u32, pub steam: String, pub from: String, at: i64 }

pub struct Infos { all: HashMap<String, Option<Info>>, tx: mpsc::Sender<(String, Info)>, rx: mpsc::Receiver<(String, Info)> }
impl Default for Infos { fn default() -> Self { let (tx, rx) = mpsc::channel(); Self { all: HashMap::new(), tx, rx } } }

fn file(g: &Game) -> String { let mut h = DefaultHasher::new(); (&g.id, art::plain(&g.name)).hash(&mut h); format!("info/{:016x}.json", h.finish()) }

/// `Err` when a site could not be reached.
fn fetch(g: &Game) -> Result<Info, ()> {
    if let Some(id) = art::steam_id(g)? {
        let v = json(&format!("https://store.steampowered.com/api/appdetails?appids={id}&l=english"))?;
        // The site answers with nothing when it is asked too often.
        if v.is_null() { return Err(()); }
        let d = &v[&id]["data"];
        let list = |k: &str| d[k].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>();
        let about = clean(d["short_description"].as_str().unwrap_or_default());
        // A search can end at a spin-off: "Minecraft" is not sold on Steam, but others with that word are.
        let sure = g.id.starts_with("Steam:") || art::known(g).is_some_and(|k| k.steam == id) || d["name"].as_str().is_some_and(|n| crate::library::same_game(n, &g.name));
        if sure && !about.is_empty() {
            return Ok(Info { about, genres: d["genres"].as_array().into_iter().flatten().filter_map(|x| x["description"].as_str().map(String::from)).collect(), developers: list("developers"), publishers: list("publishers"),
                released: d["release_date"]["date"].as_str().unwrap_or_default().into(), score: d["metacritic"]["score"].as_u64().unwrap_or(0) as u32, steam: id, from: "Steam".into(), at: now() });
        }
    }
    let v = json(&format!("https://en.wikipedia.org/w/api.php?action=query&format=json&prop=extracts&exintro=1&explaintext=1&exsentences=3&exlimit=6&generator=search&gsrlimit=6&gsrsearch={}", encode(&format!("{} video game", art::plain(&g.name)))))?;
    let found = v["query"]["pages"].as_object().into_iter().flat_map(|o| o.values()).find(|p| p["title"].as_str().is_some_and(|t| crate::library::same_game(t.split(" (").next().unwrap_or(t), &g.name)));
    let about = found.and_then(|p| p["extract"].as_str()).map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
    Ok(Info { from: if about.is_empty() { String::new() } else { "Wikipedia".into() }, about, at: now(), ..Default::default() })
}
/// Store texts carry web codes for quotes and signs.
fn clean(s: &str) -> String { [("&quot;", "\""), ("&#39;", "'"), ("&apos;", "'"), ("&lt;", "<"), ("&gt;", ">"), ("&nbsp;", " "), ("<br>", " "), ("<br />", " "), ("&amp;", "&")].iter().fold(s.to_string(), |s, (a, b)| s.replace(a, b)).trim().into() }

impl Infos {
    /// `None` while it is still being looked up.
    pub fn get(&mut self, ctx: &Context, g: &Game, web: bool) -> Option<&Info> {
        while let Ok((id, i)) = self.rx.try_recv() { self.all.insert(id, Some(i)); }
        if !self.all.contains_key(&g.id) {
            let name = file(g);
            let old = config::load::<Info>(&name);
            // Nothing found: ask again after three days.
            let fresh = old.as_ref().is_some_and(|i| now() - i.at < 86400 * if i.about.is_empty() { 3 } else { 30 });
            if fresh || !web { self.all.insert(g.id.clone(), Some(old.unwrap_or_default())); }
            else {
                self.all.insert(g.id.clone(), None);
                let (tx, ctx, g) = (self.tx.clone(), ctx.clone(), g.clone());
                thread::spawn(move || {
                    let i = match fetch(&g) {
                        Ok(i) => { let _ = std::fs::create_dir_all(config::data_dir().join("info")); let _ = config::save(&name, &i); i }
                        // Offline: what was known before still helps.
                        Err(()) => old.unwrap_or_default(),
                    };
                    let _ = tx.send((g.id, i));
                    ctx.request_repaint();
                });
            }
        }
        self.all[&g.id].as_ref()
    }
    /// Asks again for games without an answer, such as after being offline.
    pub fn retry(&mut self) { self.all.retain(|_, i| i.as_ref().is_none_or(|i| !i.about.is_empty())); }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Needs internet: cargo test -- --ignored
    #[test]
    #[ignore]
    fn finds_facts_online() {
        for (id, name, from) in [("Steam:292030", "The Witcher 3", "Steam"), ("Manual:a", "Hollow Knight", "Steam"), ("Epic:Fortnite", "Fortnite", "Wikipedia"), ("Manual:b", "Minecraft", "Wikipedia"), ("Manual:c", "zzqqxx nothing", "")] {
            let i = fetch(&Game { id: id.into(), name: name.into(), store: String::new(), dir: String::new(), launch: String::new(), exe: String::new(), anti_cheat: false }).expect("site not reachable");
            println!("{name}: {i:?}");
            assert_eq!(i.from, from, "{name}");
        }
    }
}
