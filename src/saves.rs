//! Copies of a game's saves: finds the folder, copies it when the game closes, and puts a copy back.
use crate::{analysis::now_text, config::{self, Config}, library::{self, Game, same_game}, win};
use serde::{Deserialize, Serialize};
use std::{fs, path::{Path, PathBuf}, sync::Mutex, time::SystemTime};

/// Larger folders hold more than saves.
const MOST: u64 = 300 << 20;
/// The name ending of copies made just before an older one was put back.
const SAFETY: &str = " before";
const KEEP_SAFETY: usize = 2;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Copy { pub stamp: String, pub bytes: u64, pub files: u32, pub safety: bool }

fn env(k: &str) -> PathBuf { PathBuf::from(std::env::var_os(k).unwrap_or_default()) }
fn squash(s: &str) -> String { library::plain(s).replace(' ', "") }
fn dirs(p: &Path) -> Vec<PathBuf> { fs::read_dir(p).into_iter().flatten().flatten().filter(|f| f.file_type().is_ok_and(|t| t.is_dir())).map(|f| f.path()).collect() }
fn name(p: &Path) -> String { p.file_name().unwrap_or_default().to_string_lossy().into_owned() }

/// Where a game keeps its saves. The folder the user chose comes first, then the rules of common engines, then the game's name.
pub fn find(g: &Game, exe: &str, cfg: &Config) -> Option<PathBuf> {
    if let Some(d) = cfg.save_dirs.get(&g.id).filter(|d| !d.trim().is_empty()) { return Some(PathBuf::from(d)).filter(|d| d.is_dir() && !wide(d)); }
    let exe = Path::new(if exe.is_empty() { g.exe.as_str() } else { exe });
    let (local, roaming, home, docs) = (env("LOCALAPPDATA"), env("APPDATA"), env("USERPROFILE"), crate::tune::documents());
    // Steam does not tell the program file before the first start, so the name counts too.
    let known = match name(exe).to_lowercase().as_str() {
        "crimsondesert.exe" => local.join(r"Pearl Abyss\CD\save"),
        "witcher3.exe" => docs.join(r"The Witcher 3\gamesaves"),
        "sekiro.exe" => roaming.join("Sekiro"),
        "eldenring.exe" => roaming.join("EldenRing"),
        "rdr2.exe" => docs.join(r"Rockstar Games\Red Dead Redemption 2\Profiles"),
        _ => [
            ("Sekiro Shadows Die Twice", roaming.join("Sekiro")), ("ELDEN RING", roaming.join("EldenRing")), ("The Witcher 3 Wild Hunt", docs.join(r"The Witcher 3\gamesaves")),
            ("Grand Theft Auto V Enhanced", docs.join(r"Rockstar Games\GTAV Enhanced\Profiles")), ("Grand Theft Auto V", docs.join(r"Rockstar Games\GTA V\Profiles")), ("Red Dead Redemption 2", docs.join(r"Rockstar Games\Red Dead Redemption 2\Profiles")),
            ("Metro 2033 Redux", docs.join(r"4A Games\Metro 2033")), ("Onimusha Way of the Sword", docs.join(r"CAPCOM\OnimushaWotS")),
        ].into_iter().find(|k| squash(k.0) == squash(&g.name)).map(|k| k.1).unwrap_or_default(),
    };
    let full = |d: &Path| d.is_dir() && files(d).next().is_some();
    if known.is_absolute() && full(&known) { return Some(known); }
    let stem = exe.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    // Unreal: beside the game's own content, or in the user's folder under the project's name.
    let project = exe.ancestors().find(|a| name(a).eq_ignore_ascii_case("Binaries")).and_then(Path::parent);
    let mut spots: Vec<PathBuf> = vec![];
    if let Some(p) = project { spots.push(local.join(p.file_name().unwrap_or_default()).join(r"Saved\SaveGames")); spots.push(p.join(r"Saved\SaveGames")); }
    if let Some(r) = exe.parent() { spots.extend(dirs(r).into_iter().map(|d| d.join(r"Saved\SaveGames"))); }
    // Unity writes the maker and the name of the game into a small file.
    if let Some(t) = exe.parent().and_then(|p| fs::read_to_string(p.join(format!("{stem}_Data")).join("app.info")).ok()) {
        let mut l = t.lines().map(str::trim);
        if let (Some(a), Some(b)) = (l.next(), l.next()) && !a.is_empty() && !b.is_empty() && !format!("{a}{b}").contains(['\\', '/', ':']) { spots.push(home.join(r"AppData\LocalLow").join(a).join(b)); }
    }
    if let Some(id) = g.id.strip_prefix("Steam:") && let Some(root) = win::reg_string(false, r"Software\Valve\Steam", "SteamPath") { spots.extend(dirs(&Path::new(&root).join("userdata")).into_iter().map(|u| u.join(id).join("remote"))); }
    if let Some(d) = spots.into_iter().find(|d| full(d)) { return Some(d); }
    // By name, directly or one level below the maker's folder.
    let want = [squash(&g.name), squash(&stem)];
    let hit = |d: &Path| { let n = name(d); same_game(&n, &g.name) || want.iter().any(|w| w.len() > 3 && *w == squash(&n)) };
    for root in [home.join("Saved Games"), docs.join("My Games"), docs, home.join(r"AppData\LocalLow"), roaming, local] {
        let level = dirs(&root);
        for d in level.iter().filter(|d| hit(d)).cloned().chain(level.iter().flat_map(|d| dirs(d)).filter(|d| hit(d))) {
            let inner = [r"Saved\SaveGames", "SaveGames", "Saves", "Save", "gamesaves", "savegames", "SavedGames"].iter().map(|s| d.join(s)).find(|s| full(s));
            // Without a folder called saves, only small ones are likely to be one.
            if let Some(d) = inner.or_else(|| (full(&d) && size(&d) < 60 << 20).then_some(d)) { return Some(d); }
        }
    }
    None
}
/// A drive or a whole user folder is never one game's saves.
fn wide(d: &Path) -> bool {
    let same = |a: &Path| !a.as_os_str().is_empty() && d.components().eq(a.components());
    d.components().count() < 3 || [env("USERPROFILE"), env("APPDATA"), env("LOCALAPPDATA"), crate::tune::documents(), env("SystemRoot"), env("ProgramFiles"), env("USERPROFILE").join("Desktop"), env("USERPROFILE").join(r"AppData\LocalLow")].iter().any(|a| same(a)) || config::data_dir().starts_with(d)
}

/// Not saves: logs, caches and settings. Settings have an undo of their own.
fn skip(p: &Path, dir: bool) -> bool {
    let n = name(p).to_lowercase();
    // Copies the game makes itself, as Valheim does. They only take room.
    if n.contains("_backup_") || !dir && n.ends_with(".old") { return true; }
    if dir { return ["logs", "crashes", "crashreportclient", "cache", "shadercache", "webcache", "gpucache", "unity", "screenshots"].contains(&n.as_str()); }
    [".log", ".tmp", ".dmp", ".vanta-tmp"].iter().any(|e| n.ends_with(e)) || ["player.log", "player-prev.log", "user_engine_option_save.xml", "graphicsconfig.xml"].contains(&n.as_str())
}
/// Every save in the folder with its path inside it.
fn files(root: &Path) -> impl Iterator<Item = (PathBuf, u64, Option<SystemTime>)> {
    let root = root.to_path_buf();
    let mut todo = vec![root.clone()];
    let mut ready: Vec<(PathBuf, u64, Option<SystemTime>)> = vec![];
    std::iter::from_fn(move || loop {
        if let Some(f) = ready.pop() { return Some(f); }
        for f in fs::read_dir(todo.pop()?).into_iter().flatten().flatten() {
            let (Ok(t), Ok(m), p) = (f.file_type(), f.metadata(), f.path()) else { continue };
            // Links to other places are left alone.
            if t.is_symlink() || skip(&p, t.is_dir()) { continue; }
            if t.is_dir() { todo.push(p); } else if let Ok(r) = p.strip_prefix(&root) { ready.push((r.to_path_buf(), m.len(), m.modified().ok())); }
        }
    })
}
fn size(d: &Path) -> u64 { files(d).take(20_000).map(|f| f.1).sum() }
fn print(d: &Path) -> Vec<(PathBuf, u64, Option<SystemTime>)> { let mut v: Vec<_> = files(d).collect(); v.sort(); v }

fn shelf(id: &str) -> PathBuf { config::data_dir().join("saves").join(id.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>()) }
pub fn folder(id: &str) -> PathBuf { shelf(id) }
/// Newest first.
pub fn list(id: &str) -> Vec<Copy> {
    let mut v: Vec<Copy> = dirs(&shelf(id)).into_iter().filter(|d| !name(d).ends_with(".part")).map(|d| {
        let (mut bytes, mut n) = (0, 0);
        for f in files(&d) { bytes += f.1; n += 1; }
        let stamp = name(&d);
        Copy { safety: stamp.ends_with(SAFETY), stamp, bytes, files: n }
    }).collect();
    v.sort_by(|a, b| b.stamp.cmp(&a.stamp));
    v
}

static ONE: Mutex<()> = Mutex::new(());
/// A copy that was being put back when the PC stopped gets its name back.
fn mend(id: &str) { for d in dirs(&shelf(id)) { let n = name(&d); if let Some(s) = n.strip_suffix(".hold.part") { let _ = fs::rename(&d, d.with_file_name(s)); } } }
/// Copies the saves unless the newest copy already holds the same. True when a copy was made.
pub fn keep(id: &str, from: &Path, most: usize) -> Result<bool, String> { let _one = ONE.lock(); mend(id); copy(id, from, most, false) }
fn copy(id: &str, from: &Path, most: usize, safety: bool) -> Result<bool, String> {
    if wide(from) { return Err("This folder is too general to be one game's saves.".into()); }
    let all = print(from);
    if all.is_empty() { return Err("There are no saves in this folder.".into()); }
    if all.iter().map(|f| f.1).sum::<u64>() > MOST { return Err("This folder is larger than 300 MB, so it is not copied. Choose the folder that holds only the saves.".into()); }
    let shelf = shelf(id);
    if list(id).first().is_some_and(|c| print(&shelf.join(&c.stamp)) == all) { return Ok(false); }
    let stamp = format!("{}{}", now_text().replace(':', "-"), if safety { SAFETY } else { "" });
    let part = shelf.join(format!("{stamp}.part"));
    let done = (|| {
        for (f, ..) in &all {
            let to = part.join(f);
            fs::create_dir_all(to.parent().unwrap())?;
            // Windows keeps the date of a copied file, which tells later whether anything changed.
            fs::copy(from.join(f), to)?;
        }
        // Only a finished copy gets its name.
        fs::rename(&part, shelf.join(&stamp))
    })();
    if let Err(e) = done { let _ = fs::remove_dir_all(&part); return Err(format!("The saves could not be copied: {e}")); }
    let all = list(id);
    for (kind, n) in [(false, most.max(1)), (true, KEEP_SAFETY)] { for c in all.iter().filter(|c| c.safety == kind).skip(n) { let _ = fs::remove_dir_all(shelf.join(&c.stamp)); } }
    Ok(true)
}

/// Makes the saves what they were in that copy. What is there now is copied first, so this can be taken back too.
pub fn put_back(id: &str, to: &Path, stamp: &str, most: usize) -> Result<(), String> {
    let _one = ONE.lock();
    mend(id);
    if wide(to) { return Err("This folder is too general to be one game's saves.".into()); }
    if !list(id).iter().any(|c| c.stamp == stamp) { return Err("This copy is no longer there.".into()); }
    // Held under a second name, so making room for the safety copy cannot remove it.
    let from = shelf(id).join(stamp);
    let hold = shelf(id).join(format!("{stamp}.hold.part"));
    fs::rename(&from, &hold).map_err(|e| format!("The copy could not be read: {e}"))?;
    let r = (|| {
        if files(to).next().is_some() { copy(id, to, most, true)?; }
        let new = print(&hold);
        let fail = |e: std::io::Error| format!("Not everything could be put back: {e}. The saves from before are in the newest copy.");
        for (f, ..) in &new {
            let t = to.join(f);
            fs::create_dir_all(t.parent().unwrap()).map_err(fail)?;
            fs::copy(hold.join(f), t).map_err(fail)?;
        }
        // Newer saves would be loaded first by most games. They are in the safety copy.
        for (f, ..) in print(to) { if !new.iter().any(|n| n.0 == f) { fs::remove_file(to.join(f)).map_err(fail)?; } }
        Ok(())
    })();
    let _ = fs::rename(&hold, &from);
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Uses the test profile's folder below the temporary folder, never real saves.
    #[test]
    fn copies_rotate_and_come_back() {
        let id = format!("Test:saves-{}", std::process::id());
        let d = std::env::temp_dir().join(&id.replace(':', "-")).join("game").join("saves");
        fs::create_dir_all(d.join("slot1")).unwrap();
        let put = |f: &str, s: &str| fs::write(d.join(f), s).unwrap();
        put("slot1/a.sav", "one"); put("game.log", "x"); put("user_engine_option_save.xml", "settings");
        let next = || std::thread::sleep(std::time::Duration::from_millis(1100));
        assert!(keep(&id, &d, 2).unwrap() && !keep(&id, &d, 2).unwrap());
        let first = list(&id)[0].clone();
        assert_eq!((first.files, first.bytes, first.safety), (1, 3, false));
        next(); put("slot1/a.sav", "two!"); put("b.sav", "new"); put("user_engine_option_save.xml", "newer");
        assert!(keep(&id, &d, 2).unwrap());
        next(); put("slot1/a.sav", "three");
        put_back(&id, &d, &first.stamp, 2).unwrap();
        let read = |f: &str| fs::read_to_string(d.join(f)).ok();
        assert_eq!((read("slot1/a.sav").as_deref(), read("b.sav"), read("game.log").as_deref(), read("user_engine_option_save.xml").as_deref()), (Some("one"), None, Some("x"), Some("newer")));
        // Taking it back: the copy from just before has everything.
        let safe = list(&id).into_iter().find(|c| c.safety).unwrap();
        next(); put_back(&id, &d, &safe.stamp, 2).unwrap();
        assert_eq!((read("slot1/a.sav").as_deref(), read("b.sav").as_deref()), (Some("three"), Some("new")));
        assert!(put_back(&id, &d, r"..\..", 2).is_err());
        for n in 0..3 { next(); put("slot1/a.sav", &format!("more {n}")); keep(&id, &d, 2).unwrap(); }
        assert_eq!(list(&id).iter().filter(|c| !c.safety).count(), 2);
        assert!(wide(&env("USERPROFILE")) && wide(Path::new("C:\\")) && wide(&crate::tune::documents()) && !wide(&d));
        fs::remove_dir_all(shelf(&id)).unwrap();
        fs::remove_dir_all(d.parent().unwrap().parent().unwrap()).unwrap();
    }
    /// Only looks: cargo test real_saves -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_saves_are_found() {
        let cfg: Config = config::load("config.json").unwrap_or_default();
        for g in library::scan(&cfg) { let t = std::time::Instant::now(); let d = find(&g, "", &cfg); println!("{:<30} {:>5} ms {:>6} KB  {:?}", g.name, t.elapsed().as_millis(), d.as_ref().map_or(0, |d| size(d) >> 10), d); }
    }
}
