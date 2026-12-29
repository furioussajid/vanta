//! Play time and last played dates: GOG Galaxy's records, Steam's own counter and our own log.
//! Galaxy's database is only ever read.
use crate::{cloud::{self, Entry}, config::{self, OwnTime}, epic, library::{self, Game}, win};
use libloading::{Library, Symbol};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, ffi::{CStr, CString, c_char, c_int, c_void}, fs, path::{Path, PathBuf}, ptr::null_mut, time::SystemTime};

/// A game in GOG Galaxy, installed or not. Times are seconds since 1970, 0 when unknown.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Past {
    pub key: String, pub name: String, pub minutes: u32, pub last: i64,
    /// Program file Galaxy starts for it, if one is set.
    pub exe: String,
    pub about: String, pub genres: Vec<String>, pub developers: Vec<String>, pub publishers: Vec<String>, pub released: i64, pub score: f32, /// Average of all Galaxy players, in minutes.
    pub average: u32,
    pub cover: String, pub wide: String, pub steam: String,
}

/// One stretch of play seen by Vanta.
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
pub struct Played {
    pub id: String, pub name: String, pub start: i64, pub secs: u32,
    /// Galaxy counted this one too, so it must not be added again.
    #[serde(default)]
    pub counted: bool,
}

#[derive(Default, Debug)]
pub struct History { pub past: Vec<Past>, pub played: Vec<Played>, epic: HashMap<String, u64>, steam: HashMap<String, (u32, i64)>, /// What other computers of the same account know.
    away: Vec<Entry> }
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Stats { pub minutes: u32, pub last: i64, pub sessions: u32, pub galaxy: bool, pub steam: bool, pub own: bool, pub epic: bool, pub typed: bool, pub away: bool }
impl Stats {
    pub fn source(&self) -> &'static str { if self.typed { "set by you" } else if self.away { "from your account" } else if self.epic { "Epic Games" } else if self.steam { "Steam" } else if self.galaxy { "GOG Galaxy" } else if self.own { "counted by Vanta" } else { "" } }
}

// ---- Galaxy ----------------------------------------------------------------
fn galaxy_file() -> PathBuf { PathBuf::from(std::env::var_os("ProgramData").unwrap_or_default()).join(r"GOG.com\Galaxy\storage\galaxy-2.0.db") }

/// Reads a database with the SQLite that is part of Windows.
struct Db { lib: Library, db: *mut c_void }
impl Db {
    fn open(file: &Path) -> Option<Self> {
        if !file.is_file() { return None; }
        // Without a log beside it nobody has the file open, and it can be read without leaving any trace.
        let log = PathBuf::from(format!("{}-wal", file.display())).is_file();
        let path = file.to_string_lossy().replace('\\', "/").replace('%', "%25").replace('#', "%23").replace('?', "%3f");
        let url = CString::new(format!("file:///{path}?{}", if log { "mode=ro" } else { "immutable=1" })).ok()?;
        unsafe {
            let lib = Library::new("winsqlite3.dll").ok()?;
            let mut db = null_mut();
            // 1 = read only, 0x40 = the name is a link.
            let r = lib.get::<unsafe extern "system" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int>(b"sqlite3_open_v2\0").ok()?(url.as_ptr(), &mut db, 0x41, std::ptr::null());
            let d = Self { lib, db };
            if r != 0 { return None; }
            // Galaxy may be writing at this moment.
            if let Ok(f) = d.lib.get::<unsafe extern "system" fn(*mut c_void, c_int) -> c_int>(b"sqlite3_busy_timeout\0") { f(d.db, 1500); }
            Some(d)
        }
    }
    /// All rows as text. `None` when the question itself fails, for example after Galaxy changed its layout.
    fn rows(&self, sql: &str) -> Option<Vec<Vec<String>>> {
        let sql = CString::new(sql).ok()?;
        unsafe {
            let prepare: Symbol<unsafe extern "system" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int> = self.lib.get(b"sqlite3_prepare_v2\0").ok()?;
            let step: Symbol<unsafe extern "system" fn(*mut c_void) -> c_int> = self.lib.get(b"sqlite3_step\0").ok()?;
            let count: Symbol<unsafe extern "system" fn(*mut c_void) -> c_int> = self.lib.get(b"sqlite3_column_count\0").ok()?;
            let text: Symbol<unsafe extern "system" fn(*mut c_void, c_int) -> *const c_char> = self.lib.get(b"sqlite3_column_text\0").ok()?;
            let done: Symbol<unsafe extern "system" fn(*mut c_void) -> c_int> = self.lib.get(b"sqlite3_finalize\0").ok()?;
            let mut s = null_mut();
            if prepare(self.db, sql.as_ptr(), -1, &mut s, null_mut()) != 0 { return None; }
            let (n, mut out) = (count(s), vec![]);
            let end = loop {
                match step(s) {
                    100 => out.push((0..n).map(|i| { let p = text(s, i); if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() } }).collect()),
                    r => break r,
                }
            };
            done(s);
            (end == 101).then_some(out)
        }
    }
}
impl Drop for Db { fn drop(&mut self) { unsafe { if let Ok(f) = self.lib.get::<unsafe extern "system" fn(*mut c_void) -> c_int>(b"sqlite3_close\0") { f(self.db); } } } }

const TASKS: &str = "select t.gameReleaseKey, p.executablePath from PlayTasks t join PlayTaskLaunchParameters p on p.playTaskId = t.id where t.isPrimary = 1";

/// The name Galaxy uses for the game with this program file, which lets Galaxy start it and count the time.
/// Games added by hand come first: the play time is kept there.
pub fn galaxy_key(exe: &str) -> Option<String> { galaxy_key_in(&galaxy_file(), exe) }
fn galaxy_key_in(file: &Path, exe: &str) -> Option<String> {
    let mut all: Vec<String> = Db::open(file)?.rows(TASKS)?.into_iter().filter(|r| r[1].eq_ignore_ascii_case(exe)).map(|mut r| r.swap_remove(0)).collect();
    all.sort_by_key(|k| !k.starts_with("generic_"));
    all.into_iter().next()
}
pub fn galaxy_minutes(key: &str) -> u32 {
    if !key.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c)) { return 0; }
    Db::open(&galaxy_file()).and_then(|d| d.rows(&format!("select sum(minutesInGame) from GameTimes where releaseKey = '{key}'"))).and_then(|r| r.first()?.first()?.parse().ok()).unwrap_or(0)
}

fn galaxy(file: &Path) -> Option<Vec<Past>> {
    let d = Db::open(file)?;
    // Everything in the library, plus games that were played and later taken out of it.
    let wanted = "(select releaseKey from LibraryReleases union select releaseKey from GameTimes where minutesInGame > 0)";
    let mut all: HashMap<String, Past> = d.rows(&format!("select k.releaseKey, (select sum(minutesInGame) from GameTimes t where t.releaseKey = k.releaseKey), (select max(lastPlayedDate) from LastPlayedDates l where l.gameReleaseKey = k.releaseKey) from {wanted} k"))?
        .into_iter().map(|r| (r[0].clone(), Past { key: r[0].clone(), minutes: r[1].parse().unwrap_or(0), last: utc(&r[2]).unwrap_or(0), ..Default::default() })).collect();
    for r in d.rows(TASKS).unwrap_or_default() { if let Some(p) = all.get_mut(&r[0]) { p.exe = r[1].clone(); } }
    // "original" is what Galaxy knew first; the plain one, if there, has the user's changes.
    let types = "'originalTitle','originalMeta','originalImages','summary','allGameReleases','title','meta','myFriendsActivity'";
    for r in d.rows(&format!("select p.releaseKey, t.type, p.value from GamePieces p join GamePieceTypes t on t.id = p.gamePieceTypeId where t.type in ({types}) and p.releaseKey in {wanted} order by t.type like 'original%' desc"))? {
        let (Some(p), Ok(v)) = (all.get_mut(&r[0]), serde_json::from_str::<Value>(&r[2])) else { continue };
        let list = |k: &str| v[k].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>();
        let word = |k: &str| v[k].as_str().unwrap_or_default().trim().to_string();
        match r[1].as_str() {
            "title" | "originalTitle" => if !word("title").is_empty() { p.name = word("title"); },
            "summary" => p.about = word("summary"),
            "originalImages" => (p.cover, p.wide) = (word("verticalCover"), word("background")),
            "allGameReleases" => p.steam = list("releases").iter().find_map(|k| k.strip_prefix("steam_").filter(|n| n.parse::<u32>().is_ok())).unwrap_or_default().into(),
            "myFriendsActivity" => p.average = v["game_stats"]["average_game_time"].as_u64().unwrap_or(0) as u32,
            _ => {
                for (to, k) in [(&mut p.genres, "genres"), (&mut p.developers, "developers"), (&mut p.publishers, "publishers")] { let l = list(k); if !l.is_empty() { *to = l; } }
                if let Some(d) = v["releaseDate"].as_i64() { p.released = d; }
                if let Some(s) = v["criticsScore"].as_f64() { p.score = s as f32; }
            }
        }
    }
    let mut out: Vec<Past> = all.into_values().filter(|p| !p.name.is_empty()).collect();
    out.sort_by(|a, b| b.last.cmp(&a.last).then_with(|| a.name.cmp(&b.name)));
    // Two games with one name, such as God of War, get their year.
    let names: Vec<String> = out.iter().map(|p| p.name.to_lowercase()).collect();
    for (i, p) in out.iter_mut().enumerate() { if names.iter().enumerate().any(|(j, n)| i != j && *n == names[i]) && p.released > 0 { p.name += &format!(" ({})", year(p.released)); } }
    Some(out)
}

// ---- Steam -----------------------------------------------------------------
/// Minutes and last played per app number, added up over the Steam accounts used on this PC.
fn steam_times(text: &str, out: &mut HashMap<String, (u32, i64)>) {
    let mut path: Vec<&str> = vec![];
    let mut name = "";
    for l in text.lines() {
        let mut p = l.trim().split('"').filter(|s| !s.trim().is_empty());
        match (p.next(), p.next()) {
            (Some("{"), _) => path.push(name),
            (Some("}"), _) => { path.pop(); }
            (Some(k), None) => name = k,
            (Some(k), Some(v)) => if let [.., apps, app] = path[..] && apps.eq_ignore_ascii_case("apps") {
                let at = |out: &mut HashMap<String, (u32, i64)>, f: &dyn Fn(&mut (u32, i64))| f(out.entry(app.into()).or_default());
                if k.eq_ignore_ascii_case("Playtime") { at(out, &|e| e.0 += v.parse::<u32>().unwrap_or(0)); }
                if k.eq_ignore_ascii_case("LastPlayed") { at(out, &|e| e.1 = e.1.max(v.parse().unwrap_or(0))); }
            },
            _ => {}
        }
    }
}

// ---- our own log -----------------------------------------------------------
const LOG: &str = "played.json";
pub fn log() -> Vec<Played> { config::load(LOG).unwrap_or_default() }
/// Adds a session, or updates it while it is still going.
pub fn note(p: &Played) {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock();
    let mut all = log();
    match all.iter_mut().rev().find(|x| x.id == p.id && x.start == p.start) { Some(x) => *x = p.clone(), None => all.push(p.clone()) }
    let _ = config::save(LOG, &all);
}
/// First run: sessions known from saved reports become the start of the log.
pub fn begin(games: &[Game]) {
    if config::data_dir().join(LOG).exists() { return; }
    let past = galaxy(&galaxy_file()).unwrap_or_default();
    let mut all: Vec<Played> = crate::analysis::load_reports().into_iter().filter(|r| !r.benchmark).filter_map(|r| {
        let g = games.iter().find(|g| g.name == r.game)?;
        let start = local(&r.when)?;
        Some(Played { id: g.id.clone(), name: r.game, start, secs: r.secs as u32, counted: record(&past, g).is_some_and(|p| p.last >= start) })
    }).collect();
    all.sort_by_key(|p| p.start);
    let _ = config::save(LOG, &all);
}

// ---- together --------------------------------------------------------------
/// The Galaxy record of an installed game: the same program file, the same Steam number, or the same name.
fn record<'a>(past: &'a [Past], g: &Game) -> Option<&'a Past> {
    let most = |f: &dyn Fn(&Past) -> bool| past.iter().filter(|p| f(p)).max_by_key(|p| (p.minutes, p.last));
    most(&|p| !g.exe.is_empty() && p.exe.eq_ignore_ascii_case(&g.exe))
        .or_else(|| most(&|p| !p.steam.is_empty() && g.id.strip_prefix("Steam:") == Some(&p.steam)))
        .or_else(|| most(&|p| library::same_game(&p.name, &g.name)))
}

impl History {
    /// Everything known here, and what the other computers of the account sent.
    pub fn load() -> Self {
        let mut h = Self::here();
        if cloud::account().is_some() {
            let me = cloud::this_computer();
            for c in cloud::computers().into_iter().filter(|c| c.id != me) { h.away.extend(c.record.games); h.played.extend(c.record.sessions); }
        }
        h
    }
    /// Only this computer.
    pub fn here() -> Self {
        let mut steam = HashMap::new();
        if let Some(root) = win::reg_string(false, r"Software\Valve\Steam", "SteamPath") {
            for u in fs::read_dir(Path::new(&root).join("userdata")).into_iter().flatten().flatten() {
                if let Ok(b) = fs::read(u.path().join(r"config\localconfig.vdf")) { steam_times(&String::from_utf8_lossy(&b), &mut steam); }
            }
        }
        Self { past: galaxy(&galaxy_file()).unwrap_or_default(), played: log(), epic: epic::times().all, steam, away: vec![] }
    }
    /// Changes whenever something was played or the log grew.
    pub fn stamp() -> Vec<Option<SystemTime>> {
        let db = galaxy_file();
        [db.clone(), PathBuf::from(format!("{}-wal", db.display())), config::data_dir().join(LOG), config::data_dir().join(epic::TIMES), config::data_dir().join(cloud::CACHE)].iter().map(|p| fs::metadata(p).ok()?.modified().ok()).collect()
    }
    pub fn record(&self, g: &Game) -> Option<&Past> {
        match g.id.strip_prefix("Past:") { Some(k) => self.past.iter().find(|p| p.key == k), None => record(&self.past, g) }
    }
    /// Newest first.
    pub fn sessions(&self, g: &Game) -> Vec<&Played> {
        let mut v: Vec<&Played> = self.played.iter().filter(|p| p.id == g.id || library::same_game(&p.name, &g.name)).collect();
        v.sort_by_key(|p| -p.start);
        v
    }
    fn away(&self, g: &Game) -> impl Iterator<Item = &Entry> { let id = g.id.strip_prefix("Past:").unwrap_or(&g.id).to_string(); let name = g.name.clone(); self.away.iter().filter(move |e| e.id == id || library::same_game(&e.name, &name)) }
    /// Pictures and store number: Galaxy's, else what another computer knew.
    pub fn art(&self, g: &Game) -> Option<(String, String, String, String)> {
        self.record(g).map(|p| (p.key.clone(), p.cover.clone(), p.wide.clone(), p.steam.clone())).or_else(|| self.away(g).find(|e| !e.cover.is_empty() || !e.steam.is_empty()).map(|e| (String::new(), e.cover.clone(), e.wide.clone(), e.steam.clone())))
    }
    /// Minutes counted by the shops here: Steam, then Epic.
    fn shops(&self, g: &Game) -> ((u32, i64), u32) {
        (g.id.strip_prefix("Steam:").and_then(|n| self.steam.get(n)).copied().unwrap_or_default(), g.id.strip_prefix("Epic:").and_then(|n| self.epic.get(n)).map_or(0, |s| (s / 60) as u32))
    }
    pub fn stats(&self, g: &Game, typed: Option<&OwnTime>) -> Stats {
        let (rec, own) = (self.record(g), self.sessions(g));
        let (steam, epic) = self.shops(g);
        // A shop and Galaxy count for the whole account, so the highest number holds all of it.
        let (far_store, far_galaxy, far_last) = self.away(g).fold((0, 0, 0), |a, e| (a.0.max(e.store), a.1.max(e.galaxy), a.2.max(e.last)));
        let typed = self.away(g).filter_map(|e| e.typed.as_ref()).chain(typed).max_by_key(|t| t.at);
        let near = rec.map_or(0, |r| r.minutes);
        let galaxy = near.max(far_galaxy);
        let extra = own.iter().filter(|p| !p.counted).map(|p| p.secs).sum::<u32>() / 60;
        let mut last = rec.map_or(0, |r| r.last).max(steam.1).max(far_last).max(own.first().map_or(0, |p| p.start + p.secs as i64));
        if last == 0 { last = unreal_last(&g.exe); }
        let base = Stats { last, sessions: own.len() as u32, ..Default::default() };
        // The store counts every start of its games, so its number already holds the others.
        let store = steam.0.max(epic).max(far_store);
        if store > 0 && store >= galaxy + extra { return Stats { minutes: store, steam: steam.0 == store, epic: epic == store && steam.0 < store, away: steam.0.max(epic) < store, ..base }; }
        if let Some(o) = typed { return Stats { minutes: o.minutes + own.iter().filter(|p| p.start >= o.at).map(|p| p.secs).sum::<u32>() / 60, typed: true, ..base }; }
        Stats { minutes: galaxy + extra, galaxy: near > 0 && near == galaxy, away: near < galaxy, own: extra > 0, ..base }
    }
    /// What this computer tells the account. Sessions travel on their own.
    pub fn entries(&self, games: &[Game], typed: &std::collections::BTreeMap<String, OwnTime>) -> Vec<Entry> {
        self.all(games).iter().map(|g| {
            let (steam, epic) = self.shops(g);
            let r = self.record(g).cloned().unwrap_or_default();
            Entry { id: g.id.strip_prefix("Past:").unwrap_or(&g.id).into(), name: g.name.clone(), store: steam.0.max(epic), galaxy: r.minutes, last: self.stats(g, None).last, typed: typed.get(&g.id).copied(), cover: r.cover, wide: r.wide, steam: g.id.strip_prefix("Steam:").map_or(r.steam, String::from) }
        }).chain(games.iter().filter(|g| typed.contains_key(&g.id) && self.stats(g, None) == Stats::default() && self.record(g).is_none()).map(|g| Entry { id: g.id.clone(), name: g.name.clone(), typed: typed.get(&g.id).copied(), ..Default::default() })).collect()
    }
    /// Every game with a history: Galaxy's, and those only Vanta saw. Installed ones come as themselves.
    pub fn all(&self, games: &[Game]) -> Vec<Game> {
        let away = |id: &str, name: &str| Game { id: format!("Past:{id}"), name: name.into(), store: "Past".into(), dir: String::new(), launch: String::new(), exe: String::new(), anti_cheat: false };
        let mut out: Vec<Game> = games.iter().filter(|g| { let s = self.stats(g, None); s.minutes > 0 || s.last > 0 || self.record(g).is_some() }).cloned().collect();
        let here: Vec<&str> = games.iter().filter_map(|g| self.record(g)).map(|p| p.key.as_str()).collect();
        out.extend(self.past.iter().filter(|p| !here.contains(&p.key.as_str())).map(|p| away(&p.key, &p.name)));
        for p in &self.played { if !games.iter().any(|g| g.id == p.id) && !out.iter().any(|g| library::same_game(&g.name, &p.name)) { out.push(away(&p.id, &p.name)); } }
        // Games that were only played on another computer.
        for e in &self.away { let id = format!("Past:{}", e.id); if !games.iter().any(|g| g.id == e.id) && !out.iter().chain(games).any(|g| g.id == id || library::same_game(&g.name, &e.name)) { out.push(away(&e.id, &e.name)); } }
        out
    }
}

/// Games made with Unreal write a log in a folder named after the project. Its time is the last time played.
fn unreal_last(exe: &str) -> i64 {
    let p = Path::new(exe);
    let project = p.ancestors().find(|a| a.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Binaries"))).and_then(|b| b.parent()?.file_name()).or(p.file_stem());
    let (Some(n), Some(local)) = (project, std::env::var_os("LOCALAPPDATA")) else { return 0 };
    fs::read_dir(Path::new(&local).join(n).join(r"Saved\Logs")).into_iter().flatten().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "log"))
        .filter_map(|f| f.metadata().ok()?.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).max().unwrap_or(0)
}

// ---- dates -----------------------------------------------------------------
pub fn now() -> i64 { SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) }
/// Year, month and day of a day counted from 1970.
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m, doy - (153 * mp + 2) / 5 + 1)
}
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = y - (m <= 2) as i64;
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}
/// "2026-12-27 19:58:23" in world time.
pub fn utc(s: &str) -> Option<i64> {
    let n: Vec<i64> = s.split(['-', ' ', ':', 'T']).map(|x| x.split('.').next().unwrap_or("").parse().ok()).collect::<Option<_>>()?;
    if n.len() < 6 { return None; }
    Some(days(n[0], n[1], n[2]) * 86400 + n[3] * 3600 + n[4] * 60 + n[5])
}
/// Seconds to add to world time for this PC's clock on that date, summer time included.
fn shift(t: i64) -> i64 {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::Time::SystemTimeToTzSpecificLocalTime};
    let (y, m, d) = civil(t.div_euclid(86400));
    let s = t.rem_euclid(86400);
    let from = SYSTEMTIME { wYear: y as u16, wMonth: m as u16, wDayOfWeek: 0, wDay: d as u16, wHour: (s / 3600) as u16, wMinute: (s / 60 % 60) as u16, wSecond: (s % 60) as u16, wMilliseconds: 0 };
    let mut to: SYSTEMTIME = unsafe { std::mem::zeroed() };
    if unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &from, &mut to) } == 0 { return 0; }
    days(to.wYear as i64, to.wMonth as i64, to.wDay as i64) * 86400 + to.wHour as i64 * 3600 + to.wMinute as i64 * 60 + to.wSecond as i64 - t
}
/// The same text, but by this PC's clock.
pub fn local(s: &str) -> Option<i64> { let t = utc(s)?; Some(t - shift(t - shift(t))) }

pub fn year(t: i64) -> i64 { civil(t.div_euclid(86400)).0 }
const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
/// "Today", "Yesterday", "3 days ago" or "14 March 2026".
pub fn day_text(t: i64) -> String {
    if t <= 0 { return "Never".into(); }
    let (a, b) = ((t + shift(t)).div_euclid(86400), (now() + shift(now())).div_euclid(86400));
    match b - a { 0 => "Today".into(), 1 => "Yesterday".into(), n @ 2..=6 => format!("{n} days ago"), _ => date_text(t + shift(t)) }
}
pub fn date_text(t: i64) -> String { let (y, m, d) = civil(t.div_euclid(86400)); format!("{d} {} {y}", MONTHS[m as usize - 1]) }
/// "19:58" by this PC's clock.
pub fn clock_text(t: i64) -> String { let s = (t + shift(t)).rem_euclid(86400); format!("{:02}:{:02}", s / 3600, s / 60 % 60) }
/// "14 March 2026 19:58" by this PC's clock.
pub fn stamp_text(t: i64) -> String { format!("{} {}", date_text(t + shift(t)), clock_text(t)) }
/// "92 h", "3.5 h" or "25 min".
pub fn length_text(m: u32) -> String { match m { 0 => "0 min".into(), 1..60 => format!("{m} min"), 60..600 => { let s = format!("{:.1}", m as f32 / 60.0); format!("{} h", s.trim_end_matches(".0")) } _ => format!("{} h", (m as f32 / 60.0).round()) } }

#[cfg(test)]
mod tests {
    use super::*;
    fn game(id: &str, name: &str, exe: &str) -> Game { Game { id: id.into(), name: name.into(), store: String::new(), dir: String::new(), launch: String::new(), exe: exe.into(), anti_cheat: false } }
    #[test]
    fn dates_and_lengths() {
        assert_eq!(utc("1970-01-02 00:00:01"), Some(86401));
        assert_eq!(utc("2026-12-27 19:58:23"), Some(1_798_401_503));
        assert_eq!(utc(""), None);
        for d in [-1, 0, 59, 11_016, 20_000, 20_814] { let (y, m, n) = civil(d); assert_eq!(days(y, m, n), d); }
        assert_eq!(date_text(1_431_993_600), "19 May 2015");
        let t = local("2026-12-28 01:57:03").unwrap();
        assert_eq!(clock_text(t), "01:57");
        assert_eq!([length_text(0), length_text(25), length_text(60), length_text(210), length_text(5544)], ["0 min", "25 min", "1 h", "3.5 h", "92 h"]);
    }
    #[test]
    fn times_add_up_once() {
        let p = |k: &str, n: &str, m, last, exe: &str| Past { key: k.into(), name: n.into(), minutes: m, last, exe: exe.into(), ..Default::default() };
        let s = |id: &str, n: &str, start, secs, counted| Played { id: id.into(), name: n.into(), start, secs, counted };
        let h = History { past: vec![p("g1", "The Witcher 3: Wild Hunt — Remastered", 100, 50, r"F:\W\w.exe"), p("g2", "God of War Ragnarök", 40, 70, ""), p("g3", "Raft", 0, 0, "")],
            played: vec![s("Manual:w", "W", 1000, 1200, false), s("Manual:w", "W", 9000, 600, true), s("Manual:gone", "Old Game", 5, 120, false)], epic: HashMap::from([("Fortnite".into(), 108_000)]), steam: HashMap::from([("7".into(), (500, 80))]), away: vec![] };
        let w = game("Manual:w", "W", r"f:\w\W.exe");
        assert_eq!(h.stats(&w, None), Stats { minutes: 120, last: 9600, sessions: 2, galaxy: true, own: true, ..Default::default() });
        assert_eq!(h.stats(&game("Steam:7", "Seven", ""), None).minutes, 500);
        let e = h.stats(&game("Epic:Fortnite", "Fortnite", ""), Some(&OwnTime { minutes: 60, at: 0 }));
        assert_eq!((e.minutes, e.source()), (1800, "Epic Games"));
        // Typed at time 5000: only the session after it is added.
        assert_eq!(h.stats(&w, Some(&OwnTime { minutes: 600, at: 5000 })).minutes, 610);
        // A longer name is another game.
        assert!(h.record(&game("Manual:x", "God of War", "")).is_none());
        let all = h.all(std::slice::from_ref(&w));
        assert_eq!(all.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(), ["Manual:w", "Past:g2", "Past:g3", "Past:Manual:gone"]);
        assert_eq!(h.stats(&all[1], None).minutes, 40);
        assert_eq!(h.stats(&all[3], None).minutes, 2);
    }
    #[test]
    fn computers_add_up() {
        let e = |id: &str, n: &str| Entry { id: id.into(), name: n.into(), ..Default::default() };
        let s = |id: &str, n: &str, start, secs| Played { id: id.into(), name: n.into(), start, secs, counted: false };
        let h = History { played: vec![s("Manual:here", "Raft", 100, 3600), s("Manual:there", "Raft", 200, 7200), s("Epic:F", "Fort", 900, 600)], steam: HashMap::from([("7".into(), (500, 80))]),
            away: vec![Entry { store: 520, last: 90, ..e("Steam:7", "Seven") }, Entry { galaxy: 30, ..e("Manual:there", "Raft") }, Entry { typed: Some(OwnTime { minutes: 1800, at: 500 }), ..e("Epic:F", "Fort") }, Entry { galaxy: 60, cover: "c".into(), ..e("generic_5", "Only There") }], ..Default::default() };
        // The same Steam account on both: the higher number, not the sum.
        let a = h.stats(&game("Steam:7", "Seven", ""), None);
        assert_eq!((a.minutes, a.last, a.source()), (520, 90, "from your account"));
        // Sessions of both computers, and Galaxy's count from the other one.
        assert_eq!(h.stats(&game("Manual:here", "Raft", ""), None).minutes, 30 + 60 + 120);
        // Typed on the other computer, played since.
        assert_eq!(h.stats(&game("Epic:F", "Fort", ""), None).minutes, 1810);
        let all = h.all(&[game("Manual:here", "Raft", "")]);
        assert_eq!(all.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(), ["Manual:here", "Past:Epic:F", "Past:Steam:7", "Past:generic_5"]);
        assert_eq!(h.stats(&all[3], None).minutes, 60);
        assert_eq!(h.art(&all[3]).unwrap().1, "c");
    }
    #[test]
    fn reads_steam_times() {
        let t = "\"UserLocalConfigStore\"\n{\n\"Software\"\n{\n\"apps\"\n{\n\"892970\"\n{\n\"LastPlayed\"\t\t\"1793473405\"\n\"Playtime\"\t\t\"17067\"\n\"cloud\"\n{\n\"Playtime\"\t\t\"9\"\n}\n}\n}\n}\n}";
        let mut m = HashMap::new();
        steam_times(t, &mut m);
        steam_times(t, &mut m);
        assert_eq!(m, HashMap::from([("892970".to_string(), (34134, 1793473405))]));
    }
    /// Needs GOG Galaxy: cargo test --release galaxy_here -- --ignored --nocapture
    #[test]
    #[ignore]
    fn galaxy_here() {
        let t = std::time::Instant::now();
        let h = History::load();
        println!("{} games, {} minutes, {} from Steam, {:?}", h.past.len(), h.past.iter().map(|p| p.minutes).sum::<u32>(), h.steam.len(), t.elapsed());
        for p in &h.past { println!("{} | {} | {} | {} | steam {} | {}", p.name, length_text(p.minutes), day_text(p.last), p.genres.join(","), p.steam, p.about.len()); }
        println!("{:?}", galaxy_key(r"F:\games\The Witcher 3 Wild Hunt\bin\x64\witcher3.exe"));
        assert!(!h.past.is_empty());
    }
}
