//! Everything about a game that comes from the web: description, scores, pictures, trailers, price and facts.
//! Sources: GOG's public game database, Steam's store, SteamSpy and Wikipedia. Only the game's name or
//! store number is sent. Answers are kept for two weeks, prices for three hours.
use super::art::{self, encode, json};
use crate::{config, history::{now, utc, year}, library::{Game, core_name, same_game}};
use egui::Context;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::{HashMap, hash_map::DefaultHasher}, hash::{Hash, Hasher}, sync::mpsc, thread};

#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Film { pub name: String, pub small: String, /// Address of the video, or of its YouTube page.
    pub url: String, pub youtube: bool }
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Price { pub now: String, pub was: String, pub off: u32, pub free: bool, at: i64 }
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Info {
    pub about: String, pub genres: Vec<String>, pub style: Vec<String>, pub developers: Vec<String>, pub publishers: Vec<String>, pub modes: Vec<String>,
    /// As written by the store, when the exact day is not known.
    pub released: String, pub released_at: i64,
    pub score: u32, /// Metacritic, or an average of critics.
    pub metacritic: bool, pub liked: u32, /// Average play time of all players, in minutes.
    pub average: u32, pub steam: String, pub from: String, pub films: Vec<Film>, /// Small and large link.
    pub shots: Vec<(String, String)>, pub facts: Vec<String>, pub price: Option<Price>, /// A site did not answer, so this is asked again soon.
    partial: bool, at: i64,
}

pub struct Infos { all: HashMap<String, Option<Info>>, tx: mpsc::Sender<(String, Info)>, rx: mpsc::Receiver<(String, Info)> }
impl Default for Infos { fn default() -> Self { let (tx, rx) = mpsc::channel(); Self { all: HashMap::new(), tx, rx } } }

fn file(g: &Game) -> String { let mut h = DefaultHasher::new(); (&g.id, art::plain(&g.name)).hash(&mut h); format!("info/{:016x}_2.json", h.finish()) }
fn strings(v: &Value) -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect() }
/// Store texts carry web codes for quotes and signs.
fn clean(s: &str) -> String { [("&quot;", "\""), ("&#39;", "'"), ("&apos;", "'"), ("&lt;", "<"), ("&gt;", ">"), ("&nbsp;", " "), ("<br>", " "), ("<br />", " "), ("&amp;", "&")].iter().fold(s.to_string(), |s, (a, b)| s.replace(a, b)).trim().into() }

fn price(d: &Value) -> Option<Price> {
    if d["is_free"] == true { return Some(Price { free: true, at: now(), ..Default::default() }); }
    let p = &d["price_overview"];
    let text = |k: &str| p[k].as_str().unwrap_or_default().trim_end_matches(" USD").to_string();
    let now_text = text("final_formatted");
    (!now_text.is_empty()).then(|| Price { now: now_text, was: text("initial_formatted"), off: p["discount_percent"].as_u64().unwrap_or(0) as u32, free: false, at: now() })
}
fn store(id: &str, region: &str, only_price: bool) -> Result<Value, ()> {
    let v = json(&format!("https://store.steampowered.com/api/appdetails?appids={id}&l=english&cc={region}{}", if only_price { "&filters=basic,price_overview" } else { "" }))?;
    // The site answers with nothing when it is asked too often.
    if v.is_null() { return Err(()); }
    Ok(v[id]["data"].clone())
}

/// The game in GOG's database, which also covers Steam, Epic and Galaxy's hand-added games.
fn database(kind: &str, id: &str) -> Result<Value, ()> { json(&format!("https://gamesdb.gog.com/platforms/{kind}/external_releases/{}", encode(id))) }

/// Wikipedia turns requests away for a moment when several come at once.
fn wiki(q: &str) -> Result<Value, ()> {
    let url = format!("https://en.wikipedia.org/w/api.php?action=query&format=json&{q}");
    for wait in [0, 3, 8, 15] { thread::sleep(std::time::Duration::from_secs(wait)); if let Ok(v) = json(&url) && v["error"].is_null() { return Ok(v); } }
    Err(())
}

fn text_of(title: &str) -> Result<String, ()> {
    let v = wiki(&format!("prop=extracts&explaintext=1&redirects=1&titles={}", encode(title)))?;
    let text = v["query"]["pages"].as_object().into_iter().flat_map(|o| o.values()).next().and_then(|p| p["extract"].as_str()).unwrap_or_default().to_string();
    // A film or a book of the same name is not the game, and some pages only list meanings of a word.
    let start = text.chars().take(600).collect::<String>();
    Ok(if start.contains("game") && !start.contains("may refer to") && !start.contains("may also refer to") { text } else { String::new() })
}
/// Titles an article about the game could have, the most exact first.
fn titles(name: &str, when: Option<i64>) -> Vec<String> {
    let n = name.replace(['™', '®', '©'], "");
    let words: Vec<&str> = n.split_whitespace().collect();
    // Without the edition: "Grand Theft Auto V Enhanced" is written about as "Grand Theft Auto V".
    let end = (1..=words.len()).find(|&i| core_name(&words[..i].join(" ")) == core_name(&n)).unwrap_or(words.len());
    let n = words[..end].join(" ").trim_end_matches([':', '-', ',']).trim().replace('|', " ");
    when.map(|y| format!("{n} ({y} video game)")).into_iter().chain([format!("{n} (video game)"), n.clone()]).collect()
}
/// The article about a game. Asking for titles is quick and always works; the search is often too busy.
fn article(name: &str, when: Option<i64>) -> Result<String, ()> {
    let t = titles(name, when);
    let v = wiki(&format!("prop=info&titles={}", encode(&t.join("|"))))?;
    let there: Vec<&str> = v["query"]["pages"].as_object().into_iter().flat_map(|o| o.values()).filter(|p| p["missing"].is_null()).filter_map(|p| p["title"].as_str()).collect();
    for t in t.iter().filter(|t| there.iter().any(|x| x.eq_ignore_ascii_case(t))) { let x = text_of(t)?; if !x.is_empty() { return Ok(x); } }
    Ok(String::new())
}
fn search(name: &str) -> Result<String, ()> {
    let v = wiki(&format!("list=search&srlimit=8&srsearch={}", encode(&format!("{name} video game"))))?;
    let found = v["query"]["search"].as_array().into_iter().flatten().filter_map(|x| x["title"].as_str()).find(|t| same_game(t.split(" (").next().unwrap_or(t), name)).map(String::from);
    found.map_or(Ok(String::new()), |t| text_of(&t))
}

/// Splits text into sentences. Full stops inside names such as "vs." rarely come before a capital letter.
fn sentences(t: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let c: Vec<char> = t.chars().collect();
    for (i, &x) in c.iter().enumerate() {
        out.last_mut().unwrap().push(x);
        let word = out.last().unwrap().trim_end_matches('.').rsplit(' ').next().unwrap_or("").chars().count();
        if matches!(x, '.' | '!' | '?') && word > 2 && c.get(i + 1) == Some(&' ') && c.get(i + 2).is_some_and(|n| n.is_uppercase()) { out.push(String::new()); }
    }
    out.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// One or two interesting sentences: sales, awards, budget, records, where the idea came from.
fn facts(text: &str) -> Vec<String> {
    const KINDS: &[(&[&str], i32)] = &[(&["sold", "million"], 9), (&["million", "players"], 7), (&["budget"], 8), (&["game of the year"], 7), (&["best-selling"], 7), (&["most awarded"], 9), (&["record"], 4), (&["inspired by"], 6), (&["inspiration from"], 6),
        (&["named after"], 7), (&["person team"], 7), (&["first game developed"], 6), (&["award"], 4), (&["million copies"], 7)];
    const NO: &[&str] = &["scheduled", "downloadable", "expansion", "sequel", "spin-off", "season pass", "platformer in", "player can", "players can", "delayed", "according to", "however", "did not", "criticis", "nominated", "recorded", "soundtrack", "patch", "update"];
    let intro = text.split("\n==").next().unwrap_or("");
    let mut all: Vec<(i32, usize, String)> = vec![];
    let mut order = 0;
    for (head, part) in std::iter::once((true, intro)).chain(std::iter::once((false, &text[intro.len()..]))) {
        for line in part.lines().filter(|l| !l.trim().starts_with("==")) { for s in sentences(line) {
            order += 1;
            let low = s.to_lowercase();
            let n = s.chars().count();
            if order == 1 || !(45..=210).contains(&n) || !s.ends_with('.') || NO.iter().any(|w| low.contains(w)) { continue; }
            // Outside the opening, "it" or "they" may point at anything.
            if !head && ["it ", "they ", "he ", "she ", "this ", "these ", "in these", "its ", "however", "later", "also"].iter().any(|w| low.starts_with(w)) { continue; }
            let Some((kind, worth)) = KINDS.iter().enumerate().filter(|(_, (w, _))| w.iter().all(|w| low.contains(w))).map(|(i, k)| (i, k.1)).max_by_key(|k| k.1) else { continue };
            all.push((worth + if head { 4 } else { 0 } - (n > 170) as i32, if kind == 13 { 0 } else { kind }, s));
        } }
    }
    all.sort_by_key(|a| -a.0);
    let mut out: Vec<(usize, String)> = vec![];
    // Two different kinds, or it says the same thing twice.
    for (_, kind, s) in all { if out.len() < 2 && out.iter().all(|o| o.0 != kind && !(o.1.contains("sold") && s.contains("sold"))) { out.push((kind, s)); } }
    out.into_iter().map(|o| o.1).collect()
}

/// `Err` when nothing could be reached. `early` gets everything but Wikipedia, which can take a while.
fn fetch(g: &Game, region: &str, early: impl Fn(Info)) -> Result<Info, ()> {
    // A search can end at a spin-off: "Minecraft" is not sold on Steam, but others with that word are.
    let known = art::known(g).unwrap_or_default();
    let certain = g.id.starts_with("Steam:") || !known.steam.is_empty();
    let mut base = Value::Null;
    if let Some(key) = Some(&known.key).filter(|k| !k.is_empty()) && let Some((kind, id)) = key.split_once('_') { base = database(kind, id).unwrap_or(Value::Null); }
    else if let Some(app) = g.id.strip_prefix("Epic:") { base = database("epic", app).unwrap_or(Value::Null); }
    let listed = base["game"]["releases"].as_array().into_iter().flatten().filter(|r| r["platform_id"] == "steam").filter_map(|r| r["external_id"].as_str()).map(String::from).collect::<Vec<_>>();
    let mut steam = if !g.id.starts_with("Steam:") && listed.len() == 1 { listed[0].clone() } else { art::steam_id(g)?.unwrap_or_default() };
    // Several versions: the one with this very name, else the first. An old one may no longer be sold.
    if !certain && listed.len() > 1 && !listed.contains(&steam) { steam = listed[0].clone(); }
    let sure = certain || listed.contains(&steam);
    let mut d = if steam.is_empty() { Value::Null } else { store(&steam, region, false)? };
    if !sure && !d["name"].as_str().is_some_and(|n| same_game(n, &g.name)) { steam.clear(); d = Value::Null; }
    // An old version may be off sale while a newer one is not.
    if !g.id.starts_with("Steam:") && !d.is_null() && price(&d).is_none() {
        let named = art::steam_by_name(g).ok().flatten();
        for id in named.into_iter().chain(listed.iter().take(3).cloned()).filter(|i| *i != steam).collect::<Vec<_>>() {
            if let Ok(x) = store(&id, region, false) && price(&x).is_some() && x["type"] == "game" && x["name"].as_str().is_some_and(|n| same_game(n, &g.name)) { steam = id; d = x; break; }
        }
    }
    let when = base["game"]["first_release_date"].as_str().and_then(|s| utc(&format!("{} 0:0:0", s.get(..10)?)));
    thread::scope(|s| {
        let more = s.spawn(|| if base["game"].is_null() && !steam.is_empty() { database("steam", &steam).unwrap_or(Value::Null) } else { Value::Null });
        let spy = s.spawn(|| if steam.is_empty() { Value::Null } else { json(&format!("https://steamspy.com/api.php?request=appdetails&appid={steam}")).unwrap_or(Value::Null) });
        let wiki = s.spawn(|| {
            // Stores know the full title: "The Witcher 3" is "The Witcher 3: Wild Hunt".
            let core = core_name(&g.name);
            let mut names = vec![g.name.as_str(), d["name"].as_str().unwrap_or_default(), base["game"]["title"]["*"].as_str().unwrap_or_default(), &core];
            names.retain(|n| !n.is_empty());
            names.dedup();
            for n in &names { let t = article(n, when.map(year))?; if !t.is_empty() { return Ok(t); } }
            search(names[0])
        });
        let (more, spy) = (more.join().unwrap_or(Value::Null), spy.join().unwrap_or(Value::Null));
        let b = if base["game"].is_null() { &more["game"] } else { &base["game"] };
        let first = put_together(b, &d, &spy, "", when, &steam);
        if !first.about.is_empty() { early(first); }
        let text = wiki.join().unwrap_or(Err(()));
        let partial = text.is_err() || !steam.is_empty() && spy.is_null();
        Ok(Info { partial, ..put_together(b, &d, &spy, &text.unwrap_or_default(), when, &steam) })
    })
}

fn put_together(b: &Value, d: &Value, spy: &Value, wiki: &str, when: Option<i64>, steam: &str) -> Info {
    let title = |v: &Value| v.as_array().into_iter().flatten().filter_map(|x| x["name"]["*"].as_str().or(x["name"].as_str()).map(String::from)).collect::<Vec<_>>();
    let first = |a: Vec<String>, b: Vec<String>| if a.is_empty() { b } else { a };
    let picture = |u: &str, f: &str| u.replace("{formatter}", f).replace("{ext}", "jpg");

    let mut i = Info { steam: steam.into(), at: now(), ..Default::default() };
    let (gog, short, wiki_intro) = (b["summary"]["*"].as_str().unwrap_or_default().trim().to_string(), clean(d["short_description"].as_str().unwrap_or_default()), sentences(wiki.lines().next().unwrap_or("")).into_iter().take(3).collect::<Vec<_>>().join(" "));
    let (about, from) = if gog.len() > 150 { (gog, "GOG") } else if !short.is_empty() { (short, "Steam") } else if !gog.is_empty() { (gog, "GOG") } else if !wiki_intro.is_empty() { (wiki_intro, "Wikipedia") } else { (String::new(), "") };
    (i.about, i.from) = (about, from.to_string());
    i.genres = first(title(&b["genres"]), d["genres"].as_array().into_iter().flatten().filter_map(|x| x["description"].as_str().map(String::from)).collect());
    // Tags chosen by players say more than themes. The most used ones come first.
    let mut tags: Vec<(u64, String)> = spy["tags"].as_object().into_iter().flatten().map(|(k, v)| (v.as_u64().unwrap_or(0), k.clone())).collect();
    tags.sort_by_key(|t| std::cmp::Reverse(t.0));
    i.style = first(tags.into_iter().map(|t| t.1).filter(|t| !i.genres.iter().any(|g| g.eq_ignore_ascii_case(t)) && !["Singleplayer", "Multiplayer", "Sexual Content", "Nudity", "Mature", "Gore", "Violent", "Great Soundtrack", "Free to Play"].contains(&t.as_str())).take(5).collect(), title(&b["themes"]));
    i.developers = first(strings(&d["developers"]), title(&b["developers"]));
    i.publishers = first(strings(&d["publishers"]), title(&b["publishers"]));
    i.modes = title(&b["game_modes"]);
    i.released = d["release_date"]["date"].as_str().unwrap_or_default().into();
    i.released_at = when.or_else(|| b["first_release_date"].as_str().and_then(|s| utc(&format!("{} 0:0:0", s.get(..10)?)))).unwrap_or(0);
    // The database sometimes has the date of a later version.
    if let Some(y) = wiki.split_once(" is a").and_then(|x| x.1.trim_start_matches('n').trim().get(..4)?.parse::<i64>().ok()) && i.released_at > 0 && y < year(i.released_at) { i.released_at = 0; i.released = y.to_string(); }
    let meta = d["metacritic"]["score"].as_u64().unwrap_or(0) as u32;
    (i.score, i.metacritic) = if meta > 0 { (meta, true) } else { (b["aggregated_rating"].as_f64().unwrap_or(0.0).round() as u32, false) };
    let (up, down) = (spy["positive"].as_u64().unwrap_or(0), spy["negative"].as_u64().unwrap_or(0));
    if up + down >= 100 { i.liked = (up * 100 / (up + down)) as u32; }
    i.average = spy["average_forever"].as_u64().unwrap_or(0) as u32;
    i.films = d["movies"].as_array().into_iter().flatten().filter_map(|m| Some(Film { name: m["name"].as_str()?.into(), small: m["thumbnail"].as_str()?.replace("movie.293x165.jpg", "movie.jpg"), url: m["hls_h264"].as_str()?.into(), youtube: false })).take(3).collect();
    if i.films.is_empty() {
        i.films = b["videos"].as_array().into_iter().flatten().filter(|v| v["provider"] == "youtube").filter_map(|v| { let id = v["video_id"].as_str().filter(|i| i.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)))?; Some(Film { name: v["name"].as_str().unwrap_or("Trailer").into(), small: format!("https://img.youtube.com/vi/{id}/hqdefault.jpg"), url: format!("https://www.youtube.com/watch?v={id}"), youtube: true }) }).take(2).collect();
    }
    i.shots = d["screenshots"].as_array().into_iter().flatten().filter_map(|s| Some((s["path_thumbnail"].as_str()?.into(), s["path_full"].as_str()?.into()))).take(10).collect();
    if i.shots.is_empty() { i.shots = b["screenshots"].as_array().into_iter().flatten().filter_map(|s| s["url_format"].as_str()).map(|u| (picture(u, "_ggvgm_2x"), picture(u, "_1600"))).take(10).collect(); }
    i.facts = facts(wiki);
    i.price = price(d);
    i
}

impl Infos {
    /// `None` while it is still being looked up.
    pub fn get(&mut self, ctx: &Context, g: &Game, web: bool, region: &str) -> Option<&Info> {
        while let Ok((id, i)) = self.rx.try_recv() { self.all.insert(id, Some(i)); }
        if !self.all.contains_key(&g.id) {
            let name = file(g);
            let old = config::load::<Info>(&name);
            // Nothing found: ask again after three days.
            let fresh = old.as_ref().is_some_and(|i| now() - i.at < if i.partial { 1800 } else if i.about.is_empty() { 3 * 86400 } else { 14 * 86400 });
            let stale = old.as_ref().is_some_and(|i| !i.steam.is_empty() && i.price.as_ref().is_none_or(|p| now() - p.at > 3 * 3600));
            // Known facts show at once while the price is checked.
            self.all.insert(g.id.clone(), if fresh || !web { Some(old.clone().unwrap_or_default()) } else { None });
            if web && (!fresh || stale) {
                let (tx, ctx, g, region) = (self.tx.clone(), ctx.clone(), g.clone(), region.to_string());
                thread::spawn(move || {
                    let new = if fresh { let mut i = old.clone().unwrap(); store(&i.steam, &region, true).map(|d| { i.price = price(&d); i }) } else { fetch(&g, &region, |i| { let _ = tx.send((g.id.clone(), i)); ctx.request_repaint(); }) };
                    let i = match new {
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
    /// The region for prices changed.
    pub fn forget(&mut self) { self.all.retain(|_, i| i.is_none()); let _ = std::fs::remove_dir_all(config::data_dir().join("info")); }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picks_interesting_facts() {
        let t = "Dig Deep is a 2020 game about dwarves by a small studio.\nThe game has sold over eight million units as of January 2024. It won the award for best cooperative game at an event.\n\n== Plot ==\nHe sold a million gems to the king of the caves in the story.\n== Development ==\nThe studio made it with a budget of two dollars and a lot of patience.";
        let f = facts(t);
        assert_eq!(f.len(), 2);
        assert!(f[0].contains("eight million"));
        assert!(!f[1].contains("gems"));
        assert_eq!(sentences("Made by St. Nick. It was fun. Really!").len(), 3);
    }
    #[test]
    fn titles_leave_out_the_edition() {
        assert_eq!(titles("Grand Theft Auto V Enhanced", Some(2025)), ["Grand Theft Auto V (2025 video game)", "Grand Theft Auto V (video game)", "Grand Theft Auto V"]);
        assert_eq!(titles("Red Dead Redemption II: Ultimate Edition", None)[1], "Red Dead Redemption II");
        assert_eq!(titles("Hollow Knight", None)[1], "Hollow Knight");
    }
    /// Needs internet: cargo test -- --ignored
    #[test]
    #[ignore]
    fn finds_facts_online() {
        let all = [("Manual:d", "Deep Rock Galactic"), ("Steam:292030", "The Witcher 3"), ("Manual:a", "Hollow Knight"), ("Epic:Fortnite", "Fortnite"), ("Epic:8769e24080ea413b8ebca3f1b8c50951", "Grand Theft Auto V Enhanced"), ("Manual:b", "Minecraft"), ("Steam:3405690", "EA SPORTS FC™ 26"), ("Past:x", "Red Dead Redemption II: Ultimate Edition"), ("Manual:c", "zzqqxx nothing")];
        thread::scope(|s| for (n, (id, name)) in all.into_iter().enumerate() { s.spawn(move || {
            thread::sleep(std::time::Duration::from_secs(n as u64 * 5));
            let i = fetch(&Game { id: id.into(), name: name.into(), store: String::new(), dir: String::new(), launch: String::new(), exe: String::new(), anti_cheat: false }, "US", |i| assert!(!i.about.is_empty())).expect("site not reachable");
            println!("## {name} | steam {} | {} {} from {} | {:?} | {:?} | {:?} | {} {} | score {} {} liked {} avg {} h | films {} {} shots {} | {:?}\n  FACTS {:#?}", i.steam, i.about.len(), i.about.chars().take(60).collect::<String>(), i.from, i.genres, i.style, i.developers, i.released, i.released_at, i.score, i.metacritic, i.liked, i.average / 60, i.films.len(), i.films.first().map_or("", |f| &f.url).chars().take(30).collect::<String>(), i.shots.len(), i.price, i.facts);
            assert!(!i.partial, "{name}");
            assert_eq!(i.about.is_empty(), id == "Manual:c", "{name}");
        }); });
    }
}
