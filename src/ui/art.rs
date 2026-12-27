//! Game artwork. Order: a picture the user picked, Steam's own files on this PC, our saved copies, Epic's
//! catalogue, Steam's website, then GOG and Wikipedia. Only the game's name or store id
//! is ever sent. Everything runs away from the window's thread.
use crate::{assistant::agent, config, library::{Game, guess_name}, win};
pub use crate::core::encode;
use base64::prelude::*;
use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use serde_json::Value;
use std::{collections::{HashMap, VecDeque, hash_map::DefaultHasher}, fs, hash::{Hash, Hasher}, path::{Path, PathBuf}, sync::{Arc, Mutex, atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed}, mpsc}, thread, time::{Duration, Instant}};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind { Cover, Hero, Logo, Icon }
type Key = (String, Kind);
enum Slot { Loading, Missing, Ready(TextureHandle) }

pub struct Art { slots: HashMap<Key, Slot>, heroes: VecDeque<Key>, ask: mpsc::Sender<(Key, Game)>, got: mpsc::Receiver<(Key, Option<ColorImage>)>, put: mpsc::Sender<(Key, Option<ColorImage>)>, pub web: Arc<AtomicBool> }

/// One picture found on the web, ready to be picked.
pub struct Pic { pub small: ColorImage, pub url: String, pub name: String, pub from: &'static str, pub fit: u8 }
/// A running web search. Dropping it stops the search.
pub struct Search { pub got: mpsc::Receiver<Pic>, left: Arc<AtomicUsize>, since: Instant }
impl Search {
    pub fn busy(&self) -> bool { self.left.load(Relaxed) > 0 }
    /// One slow site does not hold up the others for more than six seconds.
    pub fn ready(&self) -> bool { !self.busy() || self.since.elapsed().as_secs() >= 6 }
}

fn find(dir: &Path, names: &[&str], depth: u8) -> Option<PathBuf> {
    let all: Vec<PathBuf> = fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).collect();
    names.iter().find_map(|n| all.iter().find(|p| p.file_name().is_some_and(|f| f == *n)).cloned())
        .or_else(|| if depth == 0 { None } else { names.iter().find_map(|n| all.iter().filter(|p| p.is_dir()).find_map(|p| find(p, &[n], depth - 1))) })
}

fn files(k: Kind) -> &'static [&'static str] { match k { Kind::Cover => &["library_600x900.jpg", "library_capsule.jpg"], Kind::Hero => &["library_hero.jpg"], Kind::Logo => &["logo.png"], Kind::Icon => &[] } }

fn decode(bytes: &[u8], k: Kind) -> Option<ColorImage> {
    let img = image::load_from_memory(bytes).ok()?;
    let w = match k { Kind::Cover => 360, Kind::Hero => 1920, _ => 640 };
    let mut img = if img.width() > w { img.resize(w, u32::MAX, image::imageops::FilterType::Triangle) } else { img };
    // An upright cover standing in for wide art is blurred, so it reads as a backdrop.
    if k == Kind::Hero && img.height() >= img.width() { let h = img.width() * 9 / 16; let y = (img.height() - h) / 4; img = img.crop_imm(0, y, img.width(), h).resize(480, 270, image::imageops::FilterType::Triangle).fast_blur(9.0); }
    let img = img.to_rgba8();
    Some(ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], &img))
}

fn local(g: &Game, k: Kind, steam: &Path) -> Option<ColorImage> {
    if k != Kind::Icon && let Some(i) = fs::read(own_file(g, k)).ok().and_then(|b| decode(&b, k)) { return Some(i); }
    if k == Kind::Icon { return Some(ColorImage::from_rgba_unmultiplied([128, 128], &win::exe_icon(&g.exe, 128)?)); }
    let dir = steam.join("appcache").join("librarycache").join(g.id.strip_prefix("Steam:")?);
    decode(&fs::read(find(&dir, files(k), 1)?).ok()?, k)
}

// ---- web -------------------------------------------------------------------
/// `Err` means the site could not be reached, so the search should be repeated later.
pub fn download(url: &str) -> Result<Option<Vec<u8>>, ()> {
    if !url.starts_with("https://") { return Ok(None); }
    let mut r = agent(20).get(url).header("User-Agent", "Vanta/0.1 (game launcher)").call().map_err(|_| ())?;
    match r.status().as_u16() { 200 => {} 429 | 500.. => return Err(()), _ => return Ok(None) }
    r.body_mut().with_config().limit(16 << 20).read_to_vec().map(Some).map_err(|_| ())
}
fn folder() -> PathBuf { config::data_dir().join("art") }
fn name_file(what: impl Hash, end: &str) -> PathBuf { let mut h = DefaultHasher::new(); what.hash(&mut h); folder().join(format!("{:016x}_{end}", h.finish())) }
fn auto_file(g: &Game, k: Kind) -> PathBuf { name_file((&g.id, plain(&g.name)), &format!("{k:?}")) }
/// The picture the user picked. Not tied to the name, so renaming keeps it.
fn own_file(g: &Game, k: Kind) -> PathBuf { name_file(&g.id, &format!("{k:?}_own")) }
/// Names worth searching: what it is called, then what its folder is called.
fn names(g: &Game) -> Vec<String> {
    let mut v = vec![g.name.clone()];
    // Shops rarely list the edition or a year.
    let c = crate::library::core_name(&g.name);
    if !c.is_empty() && c != plain(&g.name) { v.push(c); }
    if g.store == "Manual" { let n = guess_name(&g.exe); if like(&n, &g.name) < 2 { v.push(n); } }
    v
}
pub fn json_text(url: &str) -> Result<String, ()> { download(url)?.and_then(|b| String::from_utf8(b).ok()).ok_or(()) }
pub fn json(url: &str) -> Result<Value, ()> { Ok(download(url)?.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)) }

pub use crate::library::plain;
/// 2 = same name, 1 = same name with an edition or subtitle after it, 0 = another game.
fn like(a: &str, b: &str) -> u8 {
    let (a, b) = (plain(a), plain(b));
    if a.is_empty() || b.is_empty() { return 0; }
    if a.replace(' ', "") == b.replace(' ', "") { return 2; }
    (a.len().min(b.len()) >= 5 && (a.starts_with(&format!("{b} ")) || b.starts_with(&format!("{a} ")))) as u8
}

/// What GOG Galaxy already knows about a game: picture links and its number on Steam.
#[derive(Clone, Default)]
pub struct Known { /// Its name in Galaxy, such as "generic_5".
    pub key: String, pub cover: String, pub wide: String, pub steam: String }
static KNOWN: Mutex<Option<HashMap<String, Known>>> = Mutex::new(None);
pub fn know(all: HashMap<String, Known>) { *KNOWN.lock().unwrap() = Some(all); }
pub fn known(g: &Game) -> Option<Known> { KNOWN.lock().unwrap().as_ref()?.get(&g.id).cloned() }

fn epic_urls(g: &Game, k: Kind) -> Vec<String> {
    let Some(app) = g.id.strip_prefix("Epic:") else { return vec![] };
    let f = PathBuf::from(std::env::var_os("ProgramData").unwrap_or_default()).join(r"Epic\EpicGamesLauncher\Data\Catalog\catcache.bin");
    let Some(all) = fs::read(f).ok().and_then(|b| BASE64_STANDARD.decode(b).ok()).and_then(|b| serde_json::from_slice::<Vec<Value>>(&b).ok()) else { return vec![] };
    let mine = |v: &&Value| v["releaseInfo"].as_array().into_iter().flatten().any(|r| r["appId"] == app);
    let Some(item) = all.iter().find(mine).or_else(|| all.iter().find(|v| v["title"].as_str().is_some_and(|t| like(t, &g.name) == 2))) else { return vec![] };
    let want: &[&str] = match k { Kind::Cover => &["DieselGameBoxTall", "OfferImageTall", "Thumbnail"], Kind::Hero => &["DieselGameBox", "OfferImageWide", "DieselStoreFrontWide"], _ => &["DieselGameBoxLogo"] };
    want.iter().flat_map(|t| item["keyImages"].as_array().into_iter().flatten().filter(move |i| i["type"] == *t)).filter_map(|i| i["url"].as_str().map(String::from)).collect()
}

/// Steam's store search: id and name, best first.
fn steam_search(q: &str) -> Result<Vec<(String, String)>, ()> {
    let v = json(&format!("https://store.steampowered.com/api/storesearch/?term={}&l=english&cc=US", encode(q)))?;
    Ok(v["items"].as_array().into_iter().flatten().filter_map(|i| Some((i["id"].as_u64()?.to_string(), i["name"].as_str()?.to_string()))).collect())
}
pub fn steam_id(g: &Game) -> Result<Option<String>, ()> {
    if let Some(id) = g.id.strip_prefix("Steam:") { return Ok(Some(id.into())); }
    if let Some(k) = known(g).filter(|k| !k.steam.is_empty()) { return Ok(Some(k.steam)); }
    steam_by_name(g)
}
pub fn steam_by_name(g: &Game) -> Result<Option<String>, ()> {
    for name in names(g) {
        let best = steam_search(&plain(&name))?.into_iter().map(|(id, n)| (like(&n, &name), id)).filter(|x| x.0 > 0).fold(None, |a: Option<(u8, String)>, x| if a.as_ref().is_none_or(|a| x.0 > a.0) { Some(x) } else { a });
        if let Some(b) = best { return Ok(Some(b.1)); }
    }
    Ok(None)
}
/// Names and picture links for several Steam games: (id, name, upright cover, wide art).
fn steam_assets(ids: &[String]) -> Result<Vec<(String, String, Option<String>, Option<String>)>, ()> {
    let ids: Vec<Value> = ids.iter().filter_map(|i| Some(serde_json::json!({ "appid": i.parse::<u32>().ok()? }))).collect();
    if ids.is_empty() { return Ok(vec![]); }
    let q = serde_json::json!({ "ids": ids, "context": { "language": "english", "country_code": "US" }, "data_request": { "include_assets": true } });
    let v = json(&format!("https://api.steampowered.com/IStoreBrowseService/GetItems/v1?input_json={}", encode(&q.to_string())))?;
    Ok(v["response"]["store_items"].as_array().into_iter().flatten()
        // 3 marks adults-only products.
        .filter(|i| !i["content_descriptorids"].as_array().into_iter().flatten().any(|d| d == 3))
        .filter_map(|i| {
            let a = &i["assets"];
            let link = |k: &str| Some(format!("https://shared.steamstatic.com/store_item_assets/{}", a["asset_url_format"].as_str()?.replace("${FILENAME}", a[k].as_str()?)));
            Some((i["id"].as_u64()?.to_string(), i["name"].as_str()?.to_string(), link("library_capsule"), link("library_hero")))
        }).collect())
}

/// GOG's catalogue: (name, upright cover, wide pictures).
fn gog(q: &str) -> Result<Vec<(String, Option<String>, Vec<String>)>, ()> {
    let v = json(&format!("https://catalog.gog.com/v1/catalog?limit=8&query=like:{}&productType=in:game&countryCode=US&locale=en-US&currencyCode=USD", encode(q)))?;
    Ok(v["products"].as_array().into_iter().flatten().filter_map(|p| {
        let wide = p["galaxyBackgroundImage"].as_str().map(String::from).into_iter().chain(p["screenshots"].as_array().into_iter().flatten().take(3).filter_map(|s| Some(s.as_str()?.replace("_{formatter}", "_1600")))).collect();
        Some((p["title"].as_str()?.to_string(), p["coverVertical"].as_str().map(String::from), wide))
    }).collect())
}

/// Lead pictures of matching Wikipedia articles: (title, link).
fn wiki(q: &str) -> Result<Vec<(String, String)>, ()> {
    let v = json(&format!("https://en.wikipedia.org/w/api.php?action=query&format=json&prop=pageimages&piprop=thumbnail&pithumbsize=600&pilicense=any&generator=search&gsrlimit=6&gsrsearch={}", encode(&format!("{q} video game"))))?;
    let mut p: Vec<&Value> = v["query"]["pages"].as_object().into_iter().flat_map(|o| o.values()).collect();
    p.sort_by_key(|p| p["index"].as_u64());
    Ok(p.into_iter().filter_map(|p| Some((p["title"].as_str()?.split(" (").next()?.to_string(), p["thumbnail"]["source"].as_str()?.to_string()))).collect())
}

/// 3 = the same name, 2 = the same with more after it, 1 = shares most words, 0 = something else.
/// Shops fill a search they cannot answer with unrelated games.
fn fits(name: &str, words: &str) -> u8 {
    match like(name, words) { 0 => {
        let (n, w) = (plain(name), plain(words));
        let (n, w): (Vec<&str>, Vec<&str>) = (n.split(' ').collect(), w.split(' ').collect());
        (w.iter().filter(|x| n.contains(x)).count() * 2 > w.len()) as u8
    } x => x + 1 }
}

/// Link to a small version of a shop's picture, where the shop has one.
fn preview(url: &str) -> String {
    if url.contains("images.gog-statics.com") { url.replace("_1600.", ".").replace(".jpg", "_ggvgm_2x.jpg").replace(".png", "_ggvgm_2x.png") } else { url.replace(".1920x1080.jpg", ".600x338.jpg") }
}

/// Everything the web offers for these words, for the user to choose from.
pub fn search(ctx: &Context, words: &str, k: Kind) -> Search {
    let (tx, got) = mpsc::channel();
    let left = Arc::new(AtomicUsize::new(3));
    for source in 0..3 {
        let (tx, left, ctx, q) = (tx.clone(), left.clone(), ctx.clone(), words.trim().to_string());
        thread::spawn(move || {
            let from = ["Steam", "GOG", "Wikipedia"][source];
            let list: Vec<(String, String)> = match source {
                _ if q.is_empty() => vec![],
                0 => steam_search(&q).and_then(|f| {
                    let ids: Vec<String> = f.into_iter().map(|x| x.0).collect();
                    let all = steam_assets(&ids)?;
                    let mut v: Vec<_> = all.iter().filter_map(|(_, n, c, h)| Some((n.clone(), if k == Kind::Hero { h.clone() } else { c.clone() }?))).collect();
                    if k == Kind::Hero && let Some((id, n, ..)) = all.first() {
                        let d = &json(&format!("https://store.steampowered.com/api/appdetails?appids={id}&l=english"))?[id]["data"];
                        v.extend(d["screenshots"].as_array().into_iter().flatten().take(8).filter_map(|s| Some((n.clone(), s["path_full"].as_str()?.to_string()))));
                    }
                    Ok(v)
                }).unwrap_or_default(),
                1 => gog(&q).unwrap_or_default().into_iter().flat_map(|(n, c, w)| if k == Kind::Hero { w } else { c.into_iter().collect() }.into_iter().map(move |u| (n.clone(), u))).collect(),
                _ => if k == Kind::Cover { wiki(&q).unwrap_or_default() } else { vec![] },
            };
            let list: Vec<_> = list.into_iter().map(|(n, u)| (fits(&n, &q), n, u)).filter(|x| x.0 > 0).collect();
            for part in list.chunks(5) {
                // A picture that will not load is left out.
                let done: Vec<_> = thread::scope(|s| part.iter().map(|(fit, n, u)| s.spawn(move || {
                    let i = image::load_from_memory(&download(&preview(u)).ok().flatten().or_else(|| download(u).ok()?)?).ok()?.thumbnail(420, 420).to_rgba8();
                    Some(Pic { small: ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], &i), url: u.clone(), name: n.clone(), from, fit: *fit })
                })).collect::<Vec<_>>().into_iter().filter_map(|j| j.join().ok().flatten()).collect());
                for p in done { if tx.send(p).is_err() { return; } }
                ctx.request_repaint();
            }
            left.fetch_sub(1, Relaxed);
            ctx.request_repaint();
        });
    }
    Search { got, left, since: Instant::now() }
}

fn web(g: &Game, k: Kind) -> Result<Option<Vec<u8>>, ()> {
    let good = |b: &Vec<u8>| image::load_from_memory(b).is_ok();
    for u in epic_urls(g, k) { if let Some(b) = download(&u)?.filter(good) { return Ok(Some(b)); } }
    let known = known(g).unwrap_or_default();
    if k == Kind::Cover && let Some(b) = download(&known.cover)?.filter(good) { return Ok(Some(b)); }
    let mut wide = None;
    if let Some(id) = steam_id(g)? {
        for f in files(k).iter().take(1) { if let Some(b) = download(&format!("https://shared.steamstatic.com/store_item_assets/steam/apps/{id}/{f}"))?.filter(good) { return Ok(Some(b)); } }
        if k != Kind::Logo && let Some((_, _, cover, hero)) = steam_assets(std::slice::from_ref(&id))?.pop() && let Some(u) = if k == Kind::Hero { hero } else { cover } && let Some(b) = download(&u)?.filter(good) { return Ok(Some(b)); }
        if k != Kind::Logo {
            // Newer games keep their pictures under other names; the store page lists them.
            let d = &json(&format!("https://store.steampowered.com/api/appdetails?appids={id}&l=english"))?[&id]["data"];
            let u = if k == Kind::Hero { d["screenshots"][0]["path_full"].as_str().or(d["header_image"].as_str()) } else { d["header_image"].as_str() };
            wide = u.map(String::from);
            if k == Kind::Hero && let Some(u) = &wide && let Some(b) = download(u)?.filter(good) { return Ok(Some(b)); }
        }
    }
    if k == Kind::Logo { return Ok(None); }
    for name in names(g) {
        let found = gog(&plain(&name))?.into_iter().find(|x| like(&x.0, &name) == 2);
        if let Some(u) = found.and_then(|(_, c, w)| if k == Kind::Hero { w.into_iter().next() } else { c }) && let Some(b) = download(&u)?.filter(good) { return Ok(Some(b)); }
        // A real upright cover beats a wide banner cropped to fit.
        if let Some((_, u)) = wiki(&plain(&name))?.into_iter().find(|p| like(&p.0, &name) == 2) && let Some(b) = download(&u)?.filter(good) { return Ok(Some(b)); }
    }
    if k == Kind::Hero && let Some(b) = download(&known.wide)?.filter(good) { return Ok(Some(b)); }
    match wide { Some(u) => Ok(download(&u)?.filter(good)), None => Ok(None) }
}

fn saved(g: &Game, k: Kind, allowed: bool) -> Option<ColorImage> {
    let f = auto_file(g, k);
    if let Ok(m) = fs::metadata(&f) {
        // An empty file means nothing was found. Look again after three days.
        if m.len() > 0 { return decode(&fs::read(&f).ok()?, k); }
        if m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e < Duration::from_secs(3 * 86400)) { return None; }
    }
    if !allowed { return None; }
    let b = web(g, k).ok()?.unwrap_or_default();
    let _ = fs::create_dir_all(folder());
    let _ = fs::write(&f, &b);
    decode(&b, k)
}

/// Icons are drawn much smaller than they are stored. Smaller copies keep their edges clean.
const SMOOTH: TextureOptions = TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..TextureOptions::LINEAR };

impl Art {
    pub fn new(ctx: &Context) -> Self {
        let (ask, rx) = mpsc::channel::<(Key, Game)>();
        let (tx, got) = mpsc::channel();
        let (far, far_rx) = mpsc::channel::<(Key, Game)>();
        let far_rx = Arc::new(Mutex::new(far_rx));
        let web = Arc::new(AtomicBool::new(true));
        let (tx2, ctx2, web2, put) = (tx.clone(), ctx.clone(), web.clone(), tx.clone());
        // Slow downloads get their own thread and never hold up files on disk.
        for _ in 0..3 {
            let (tx, ctx, web, rx) = (tx2.clone(), ctx2.clone(), web2.clone(), far_rx.clone());
            thread::spawn(move || loop {
                let Ok((key, g)) = rx.lock().unwrap().recv() else { return };
                let i = saved(&g, key.1, web.load(Relaxed));
                if tx.send((key, i)).is_err() { return; }
                ctx.request_repaint();
            });
        }
        let ctx = ctx.clone();
        thread::spawn(move || {
            let steam = PathBuf::from(win::reg_string(false, r"Software\Valve\Steam", "SteamPath").unwrap_or_default());
            for (key, g) in rx {
                let i = local(&g, key.1, &steam);
                if i.is_none() && key.1 != Kind::Icon { let _ = far.send((key, g)); continue; }
                if tx.send((key, i)).is_err() { return; }
                ctx.request_repaint();
            }
        });
        Self { slots: HashMap::new(), heroes: VecDeque::new(), ask, got, put, web }
    }
    fn key(g: &Game, k: Kind) -> Key { (format!("{}|{}", g.id, g.name), k) }
    /// Frees the pictures of games that are not installed once their page is left.
    pub fn drop_past(&mut self) { self.slots.retain(|k, s| !(k.0.starts_with("Past:") && k.1 == Kind::Cover && matches!(s, Slot::Ready(_)))); }
    /// Looks again for every picture that was not found before.
    pub fn retry(&mut self) {
        for e in fs::read_dir(folder()).into_iter().flatten().flatten() { if e.metadata().is_ok_and(|m| m.is_file() && m.len() == 0) { let _ = fs::remove_file(e.path()); } }
        self.slots.retain(|_, s| !matches!(s, Slot::Missing));
    }
    /// Forgets one game's pictures, picked ones too, and finds them again.
    pub fn refresh(&mut self, g: &Game) {
        for k in [Kind::Cover, Kind::Hero, Kind::Logo] { let _ = fs::remove_file(auto_file(g, k)); let _ = fs::remove_file(own_file(g, k)); self.slots.remove(&Self::key(g, k)); }
    }
    /// Downloads everything again. Pictures the user picked stay.
    pub fn refresh_all(&mut self) {
        for e in fs::read_dir(folder()).into_iter().flatten().flatten() { if !e.file_name().to_string_lossy().ends_with("_own") { let _ = fs::remove_file(e.path()); } }
        self.slots.clear();
        self.heroes.clear();
    }
    /// Uses this web picture from now on. The result says whether it worked.
    pub fn choose(&mut self, ctx: &Context, g: &Game, k: Kind, url: String) -> mpsc::Receiver<bool> {
        let (tx, rx) = mpsc::channel();
        let (put, ctx, key, f) = (self.put.clone(), ctx.clone(), Self::key(g, k), own_file(g, k));
        thread::spawn(move || {
            let b = download(&url).ok().flatten();
            let i = b.as_ref().and_then(|b| decode(b, k));
            let ok = i.is_some() && fs::create_dir_all(folder()).is_ok() && fs::write(&f, b.unwrap_or_default()).is_ok();
            if ok { let _ = put.send((key, i)); }
            let _ = tx.send(ok);
            ctx.request_repaint();
        });
        rx
    }
    fn slot(&mut self, ctx: &Context, g: &Game, k: Kind) -> &Slot {
        while let Ok((key, i)) = self.got.try_recv() {
            let s = i.map_or(Slot::Missing, |i| Slot::Ready(ctx.load_texture(format!("{key:?}"), i, if key.1 == Kind::Icon { SMOOTH } else { TextureOptions::LINEAR })));
            if key.1 == Kind::Hero { self.heroes.push_back(key.clone()); if self.heroes.len() > 4 && let Some(old) = self.heroes.pop_front() { self.slots.remove(&old); } }
            self.slots.insert(key, s);
        }
        let key = Self::key(g, k);
        self.slots.entry(key.clone()).or_insert_with(|| { let _ = self.ask.send((key, g.clone())); Slot::Loading })
    }
    pub fn get(&mut self, ctx: &Context, g: &Game, k: Kind) -> Option<TextureHandle> { match self.slot(ctx, g, k) { Slot::Ready(t) => Some(t.clone()), _ => None } }
    pub fn missing(&mut self, ctx: &Context, g: &Game, k: Kind) -> bool { matches!(self.slot(ctx, g, k), Slot::Missing) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_match_only_the_same_game() {
        assert_eq!(like("Hollow Knight", "HollowKnight_x64"), 2);
        assert_eq!(like("Sekiro™: Shadows Die Twice", "sekiro"), 1);
        assert_eq!(like("Hollow Knight: Silksong", "Celeste"), 0);
        assert_eq!(like("Rust", "Rusty Lake"), 0);
    }
    /// Needs internet: cargo test -- --ignored
    #[test]
    #[ignore]
    fn finds_art_online() {
        for (id, name) in [("GOG:1", "Hollow Knight"), ("Manual:x", "celeste"), ("Manual:y", "Minecraft"), ("Epic:Fortnite", "Fortnite"), ("Manual:z", "zzqqxx nothing")] {
            let g = Game { id: id.into(), name: name.into(), store: String::new(), dir: String::new(), launch: String::new(), exe: String::new(), anti_cheat: false };
            for k in [Kind::Cover, Kind::Hero, Kind::Logo] {
                let b = web(&g, k).expect("site not reachable");
                println!("{name} {k:?} {:?}", b.as_ref().and_then(|b| decode(b, k)).map(|i| i.resolution()));
                if k != Kind::Logo { assert_eq!(b.is_some(), id != "Manual:z", "{name} {k:?}"); }
            }
        }
    }
    #[test]
    fn unrelated_search_results_are_dropped() {
        let f = |n| fits(n, "deep rock galactic");
        assert_eq!([f("Deep Rock Galactic"), f("Deep Rock Galactic: Survivor"), f("Star Ruler 2"), f("Dungeon of the ENDLESS")], [3, 2, 0, 0]);
        assert_eq!(fits("The Witcher 3: Wild Hunt", "witcher 3"), 1);
    }
    /// Needs internet: cargo test -- --ignored
    #[test]
    #[ignore]
    fn finds_a_code_named_game_and_offers_choices() {
        let exe = r"D:\Games\Deep.Rock.Galactic.v1.40.134249.0-GOG\Deep Rock Galactic\FSD.exe";
        let g = Game { id: format!("Manual:{exe}"), name: "FSD".into(), store: "Manual".into(), dir: exe.into(), launch: exe.into(), exe: exe.into(), anti_cheat: false };
        let i = decode(&web(&g, Kind::Cover).unwrap().unwrap(), Kind::Cover).unwrap();
        assert!(i.height() > i.width());
        for k in [Kind::Cover, Kind::Hero] {
            let s = search(&Context::default(), "Hollow Knight", k);
            let all: Vec<Pic> = s.got.iter().collect();
            for p in &all { println!("{k:?} {} {} {:?}", p.from, p.name, p.small.resolution()); }
            assert!(all.len() > 4 && !s.busy());
        }
    }
}
