//! Finds installed games in Steam, Epic, EA and GOG, plus games added by hand.
use crate::{config::{Config, Start, StartBy}, win};
use serde::{Deserialize, Serialize};
use std::{fs, path::{Path, PathBuf}};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Game {
    pub id: String,
    pub name: String,
    pub store: String,
    /// Any process running from this folder counts as the game.
    pub dir: String,
    pub launch: String,
    /// Program file whose icon stands in when there is no artwork.
    pub exe: String,
    pub anti_cheat: bool,
}

/// Games known to use anti-cheat. Used only when anti-cheat mode is on Auto.
const ANTI_CHEAT: &[&str] = &["fortnite", "fc 26", "fc 25", "fc26", "fc25", "valorant", "apex legends", "counter-strike", "call of duty", "rainbow six",
    "battlefield", "pubg", "rust", "destiny 2", "overwatch", "league of legends", "marvel rivals", "the finals", "escape from tarkov", "dead by daylight",
    "rocket league", "genshin", "roblox", "grand theft auto v", "gta v", "faceit", "helldivers", "elden ring", "arc raiders"];
pub fn uses_anti_cheat(name: &str) -> bool {
    let n = name.to_lowercase().replace(['™', '®'], "");
    ANTI_CHEAT.iter().any(|k| if *k == "rust" { n == "rust" } else { n.contains(k) })
}

fn game(store: &str, id: &str, name: String, dir: String, launch: String) -> Game {
    Game { id: format!("{store}:{id}"), anti_cheat: uses_anti_cheat(&name), name, store: store.into(), dir, exe: if launch.ends_with(".exe") { launch.clone() } else { String::new() }, launch }
}

/// Reads `"key"  "value"` from Valve's text format.
pub fn vdf_values(text: &str, key: &str) -> Vec<String> {
    text.lines().filter_map(|l| {
        let mut p = l.trim().split('"').filter(|s| !s.trim().is_empty());
        (p.next()? .eq_ignore_ascii_case(key)).then(|| p.next().unwrap_or_default().replace("\\\\", "\\"))
    }).collect()
}

fn steam(out: &mut Vec<Game>) {
    let Some(root) = win::reg_string(false, r"Software\Valve\Steam", "SteamPath") else { return };
    let mut libs = vec![root.replace('/', "\\")];
    if let Ok(t) = fs::read_to_string(Path::new(&root).join("steamapps/libraryfolders.vdf")) { libs.extend(vdf_values(&t, "path")); }
    for lib in libs {
        for f in fs::read_dir(Path::new(&lib).join("steamapps")).into_iter().flatten().flatten() {
            let n = f.file_name().to_string_lossy().into_owned();
            if !(n.starts_with("appmanifest_") && n.ends_with(".acf")) { continue; }
            let Ok(t) = fs::read_to_string(f.path()) else { continue };
            let one = |k| vdf_values(&t, k).into_iter().next().unwrap_or_default();
            let (id, name, dir) = (one("appid"), one("name"), one("installdir"));
            // Not games: Steam's shared runtime package and Wallpaper Engine.
            if id.is_empty() || dir.is_empty() || ["228980", "431960"].contains(&id.as_str()) || name.starts_with("Proton") { continue; }
            let path = Path::new(&lib).join("steamapps").join("common").join(dir);
            if path.is_dir() { out.push(game("Steam", &id, name, path.to_string_lossy().into(), format!("steam://rungameid/{id}"))); }
        }
    }
}

fn epic(out: &mut Vec<Game>) {
    let dir = PathBuf::from(std::env::var_os("ProgramData").unwrap_or_default()).join(r"Epic\EpicGamesLauncher\Data\Manifests");
    for f in fs::read_dir(dir).into_iter().flatten().flatten() {
        if f.path().extension().is_none_or(|e| e != "item") { continue; }
        let Some(j) = fs::read(f.path()).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) else { continue };
        let s = |k: &str| j[k].as_str().unwrap_or_default().to_string();
        let (app, loc) = (s("AppName"), s("InstallLocation"));
        // Add-on packages have no executable of their own.
        if s("LaunchExecutable").is_empty() || !Path::new(&loc).is_dir() { continue; }
        let launch = format!("com.epicgames.launcher://apps/{app}?action=launch&silent=true");
        let mut g = game("Epic", &app, s("DisplayName"), loc.replace('/', "\\"), launch);
        g.exe = Path::new(&g.dir).join(s("LaunchExecutable").replace('/', "\\")).to_string_lossy().into();
        out.push(g);
    }
}

/// Largest likely game executable in a folder. Used for stores without a launch link.
fn main_exe(dir: &Path) -> Option<PathBuf> {
    let skip = ["unins", "crash", "setup", "redist", "installer", "touchup", "cleanup", "anticheat", "launcher_helper"];
    fs::read_dir(dir).ok()?.flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")))
        .filter(|p| { let n = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase(); !skip.iter().any(|s| n.contains(s)) })
        .max_by_key(|p| fs::metadata(p).map(|m| m.len()).unwrap_or(0))
}

fn registry_store(out: &mut Vec<Game>, store: &str, key: &str, name_value: &str, dir_value: &str) {
    for sub in win::reg_subkeys(key) {
        let k = format!(r"{key}\{sub}");
        let Some(dir) = win::reg_string(true, &k, dir_value).filter(|d| Path::new(d).is_dir()) else { continue };
        let name = win::reg_string(true, &k, name_value).unwrap_or_else(|| sub.clone());
        if let Some(exe) = main_exe(Path::new(&dir)) {
            out.push(game(store, &sub, name, dir.trim_end_matches('\\').into(), exe.to_string_lossy().into()));
        }
    }
}

/// "Deep.Rock.Galactic.v1.40-GOG" becomes "Deep Rock Galactic".
fn tidy(name: &str) -> String {
    let mut s = String::new();
    let mut depth = 0;
    for c in name.chars() { match c { '[' | '(' | '{' => depth += 1, ']' | ')' | '}' => depth = (depth - 1).max(0), _ if depth == 0 => s.push(c), _ => {} } }
    let s = if s.trim().contains(' ') { s.replace('_', " ") } else { s.replace(['.', '_', '-'], " ") };
    let version = |w: &str| { let w = w.to_lowercase(); w.strip_prefix('v').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())) || w == "build" || w == "repack" };
    s.split_whitespace().enumerate().take_while(|(i, w)| *i == 0 || !version(w)).map(|x| x.1).collect::<Vec<_>>().join(" ").trim_matches([' ', '-']).into()
}

const INSIDE: &[&str] = &["bin", "binaries", "win64", "win32", "windows", "x64", "x86", "bin64", "bin32", "game", "build", "release", "retail", "engine", "system", "client", "launcher", "app", "content", "files"];
const ABOVE: &[&str] = &["games", "common", "steamapps", "steamlibrary", "program files", "program files (x86)", "downloads", "desktop", "documents", "users", "epic games", "gog games", "ea games", "apps", "programs", "my games", "temp"];
/// "Games 5" and "Games" are places to keep games, not games.
fn is_shelf(low: &str) -> bool { ABOVE.contains(&low.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ')) || low.starts_with("games ") }
/// The whole folder of a game, also when only its program file is known. None when that file lies loose among others.
pub fn root(g: &Game) -> Option<PathBuf> {
    let d = Path::new(&g.dir);
    if d.is_dir() { return Some(d.into()); }
    let mut best = None;
    let mut unreal = false;
    for a in Path::new(if g.dir.is_empty() { &g.exe } else { &g.dir }).ancestors().skip(1) {
        let Some(n) = a.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { break };
        if INSIDE.contains(&n.as_str()) { unreal |= n == "binaries"; continue; }
        if is_shelf(&n) { break; }
        best = Some(a.to_path_buf());
        // Unreal games have one more folder around the project.
        if unreal { unreal = false; continue; }
        break;
    }
    best
}

/// A readable name for a game added by hand. The folder usually says more than the
/// program file, which can be "FSD.exe" or "Game-Win64-Shipping.exe".
pub fn guess_name(exe: &str) -> String {
    let p = Path::new(exe);
    let stem = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    // Unreal games sit in <name>\\<project>\\Binaries\\Win64, and the project can be a code name.
    let (mut unreal, mut project) = (false, None);
    for d in p.ancestors().skip(1) {
        let Some(n) = d.file_name().map(|n| n.to_string_lossy().into_owned()) else { break };
        let low = n.to_lowercase();
        if INSIDE.contains(&low.as_str()) { unreal |= low == "binaries"; continue; }
        if is_shelf(&low) { break; }
        let t = tidy(&n);
        if t.is_empty() { continue; }
        if unreal && project.is_none() { project = Some(t); continue; }
        return t;
    }
    if let Some(p) = project { return p; }
    let t = tidy(stem.split("-Win").next().unwrap_or(&stem));
    if t.is_empty() { stem } else { t }
}

/// "HollowKnight_x64" and "Hollow Knight™" both become "hollow knight".
pub fn plain(name: &str) -> String {
    let mut out = String::new();
    let mut low = false;
    for c in name.chars().filter(|c| !"™®©'’".contains(*c)) {
        if c.is_uppercase() && low { out.push(' '); }
        low = c.is_lowercase();
        if c.is_alphanumeric() { out.extend(c.to_lowercase()); } else { out.push(' '); }
    }
    out.split_whitespace().filter(|w| !["x64", "x86", "win64", "win32", "shipping", "launcher", "game"].contains(w)).collect::<Vec<_>>().join(" ")
}
/// The name without edition words, with "II" written as 2 and without a year at the end:
/// "Red Dead Redemption II: Ultimate Edition" becomes "red dead redemption 2".
pub fn core_name(s: &str) -> String {
    let s = match s.rsplit_once(" (") { Some((a, y)) if y.len() == 5 && y[..4].bytes().all(|b| b.is_ascii_digit()) => a, _ => s };
    let p = plain(s).replace("game of the year", "goty").replace("of the year", "goty");
    p.split(' ').filter(|w| !["goty", "deluxe", "ultimate", "gold", "definitive", "complete", "enhanced", "standard", "premium", "anniversary", "digital", "edition", "remastered"].contains(w))
        .map(|w| match w { "ii" => "2", "iii" => "3", "iv" => "4", "v" => "5", "vi" => "6", "vii" => "7", "viii" => "8", w => w }).collect::<Vec<_>>().join(" ")
}
/// The same game, whatever the edition.
pub fn same_game(a: &str, b: &str) -> bool { let (a, b) = (core_name(a).replace(' ', ""), core_name(b).replace(' ', "")); !a.is_empty() && a == b }

/// Store apps in the order they are shown: link name, title, and the store its games are listed under.
const LAUNCHERS: &[(&str, &str, &str)] = &[("com.epicgames.launcher", "Epic Games", "Epic"), ("steam", "Steam", "Steam"), ("goggalaxy", "GOG Galaxy", "GOG"), ("origin2", "EA app", "EA"),
    ("uplay", "Ubisoft Connect", ""), ("battlenet", "Battle.net", ""), ("riotclient", "Riot Client", ""), ("rockstar", "Rockstar Games", ""), ("playnite", "Playnite", "")];

/// The program in a command line such as `"C:\Steam\steam.exe" -- "%1"`. Quotes may be missing.
fn program(cmd: &str) -> Option<&str> { let c = cmd.trim_start_matches('"'); Some(&c[..c.to_ascii_lowercase().find(".exe")? + 4]) }

/// Installed launchers. Each one registers its own kind of link with Windows, which says where it is.
pub fn launchers() -> Vec<Game> {
    LAUNCHERS.iter().filter_map(|(link, name, store)| {
        let key = format!(r"Software\Classes\{link}\shell\open\command");
        let exe = [false, true].into_iter().filter_map(|machine| win::reg_string(machine, &key, "")).find_map(|c| program(&c).filter(|p| Path::new(p).is_file()).map(String::from))?;
        Some(Game { id: format!("Launcher:{link}"), name: name.to_string(), store: store.to_string(), dir: String::new(), launch: exe.clone(), exe, anti_cheat: false })
    }).collect()
}

/// A launcher added by hand.
pub fn own_launcher(m: &crate::config::ManualGame) -> Game { Game { id: format!("Launcher:{}", m.exe), name: m.name.clone(), store: String::new(), dir: String::new(), launch: m.exe.clone(), exe: m.exe.clone(), anti_cheat: false } }

/// The game's own program file: chosen by the user, known from the store, or the likeliest one.
pub fn game_exe(g: &Game, s: &Start) -> Option<String> {
    if matches!(s.by, StartBy::Game | StartBy::Launcher) && !s.program.is_empty() { return Some(s.program.clone()); }
    if !g.exe.is_empty() { return Some(g.exe.clone()); }
    main_exe(Path::new(&g.dir)).map(|p| p.to_string_lossy().into())
}

/// This launcher can start this game by itself.
pub fn knows(launcher: &str, g: &Game) -> bool { matches!((launcher, g.store.as_str()), ("Launcher:goggalaxy", "GOG") | ("Launcher:steam", "Steam") | ("Launcher:com.epicgames.launcher", "Epic")) }

/// Something to open: a program or link, and its arguments.
#[derive(Clone, PartialEq, Debug)]
pub struct Open { pub target: String, pub args: String }

/// What to open for a game. The first part, if any, is a launcher that must be running before the second.
/// `galaxy` is the name Galaxy has for the game, which it can start by itself.
pub fn plan(g: &Game, s: &Start, launchers: &[Game], galaxy: Option<&str>) -> Result<(Option<Open>, Open), String> {
    let open = |target: &str, args: &str| Open { target: target.into(), args: args.trim().into() };
    let number = g.id.split_once(':').map_or("", |x| x.1);
    let launcher = |id: &str| launchers.iter().find(|l| l.id == id);
    let own = || game_exe(g, s).map(|e| open(&e, &s.args)).ok_or_else(|| format!("Choose the program file of {} under Options.", g.name));
    match s.by {
        StartBy::Normal => match launcher("Launcher:steam").filter(|_| g.store == "Steam" && !s.args.trim().is_empty()) {
            Some(l) => Ok((None, open(&l.exe, &format!("-applaunch {number} {}", s.args.trim())))),
            None => Ok((None, open(&g.launch, if g.launch.to_lowercase().ends_with(".exe") { &s.args } else { "" }))),
        },
        StartBy::Game => Ok((None, own()?)),
        StartBy::Launcher => {
            let l = launcher(&s.launcher).ok_or_else(|| format!("The launcher chosen for {} is not installed. Change it under Options.", g.name))?;
            if l.id == "Launcher:goggalaxy" && let Some(key) = galaxy {
                let dir = game_exe(g, s).and_then(|e| Some(Path::new(&e).parent()?.to_string_lossy().into_owned())).unwrap_or(g.dir.clone());
                return Ok((Some(open(&l.exe, "")), open(&l.exe, &format!("/command=runGame /gameId={key} /path=\"{dir}\""))));
            }
            if !knows(&l.id, g) { return Ok((Some(open(&l.exe, "")), own()?)); }
            if g.store != "GOG" { return Ok((None, open(&g.launch, ""))); }
            Ok((None, open(&l.exe, &format!("/command=runGame /gameId={number} /path=\"{}\"", g.dir))))
        }
        StartBy::Program => {
            if s.program.is_empty() { return Err(format!("Choose the program that starts {} under Options.", g.name)); }
            let file = game_exe(g, s).unwrap_or_default();
            Ok((None, open(&s.program, &s.args.replace("{game}", &format!("\"{file}\"")))))
        }
    }
}

/// How a game is taken off this PC.
#[derive(Clone, PartialEq, Debug)]
pub enum Uninstall { Steam(String), Own(String, String), /// Nothing knows how to remove it, so its folder is shown.
    Folder(PathBuf), List }

/// The uninstaller that Windows lists for exactly this folder. A name alone is not enough: there may be a second copy elsewhere.
pub fn uninstall(g: &Game) -> Uninstall {
    if let Some(id) = g.id.strip_prefix("Steam:") { return Uninstall::Steam(id.into()); }
    let root = root(g);
    if let Some(r) = &root {
        for key in [r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall", r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"] {
            for sub in win::reg_subkeys(key) {
                let k = format!(r"{key}\{sub}");
                if !win::reg_string(true, &k, "InstallLocation").is_some_and(|l| same_folder(&l, r)) { continue; }
                if let Some((exe, args)) = win::reg_string(true, &k, "UninstallString").and_then(|c| command(&c)) && (Path::new(&exe).is_file() || exe.to_lowercase().starts_with("msiexec")) { return Uninstall::Own(exe, args); }
            }
        }
    }
    match root { Some(r) if g.store == "Manual" => Uninstall::Folder(r), _ => Uninstall::List }
}
fn same_folder(a: &str, b: &Path) -> bool {
    let flat = |s: &str| s.trim().trim_matches('"').replace('/', "\\").trim_end_matches('\\').to_lowercase();
    !flat(a).is_empty() && flat(a) == flat(&b.to_string_lossy())
}
/// Splits a command line into the program and what follows. The path is not always in quotes.
fn command(c: &str) -> Option<(String, String)> {
    let c = c.trim();
    let (exe, args) = match c.strip_prefix('"') { Some(r) => r.split_once('"')?, None => c.split_at(c.to_ascii_lowercase().find(".exe")? + 4) };
    Some((exe.into(), args.trim().into()))
}

pub fn scan(cfg: &Config) -> Vec<Game> {
    let mut out = vec![];
    steam(&mut out);
    epic(&mut out);
    registry_store(&mut out, "EA", r"SOFTWARE\WOW6432Node\EA Games", "DisplayName", "Install Dir");
    registry_store(&mut out, "EA", r"SOFTWARE\EA Games", "DisplayName", "Install Dir");
    registry_store(&mut out, "GOG", r"SOFTWARE\WOW6432Node\GOG.com\Games", "gameName", "path");
    for m in &cfg.manual_games {
        out.push(game("Manual", &m.exe, m.name.clone(), m.exe.clone(), m.exe.clone()));
    }
    out.retain(|g| !cfg.removed_games.iter().any(|r| r.id == g.id));
    out.sort_by_key(|g| g.name.to_lowercase());
    let mut seen = std::collections::HashSet::new();
    out.retain(|g| seen.insert(g.dir.to_lowercase()));
    out
}

/// Which game, if any, owns this executable path.
pub fn find<'a>(games: &'a [Game], exe: &str) -> Option<&'a Game> {
    let exe = exe.to_lowercase();
    games.iter().filter(|g| {
        let d = g.dir.to_lowercase();
        exe == d || exe.strip_prefix(&d).is_some_and(|r| r.starts_with('\\'))
    }).max_by_key(|g| g.dir.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_vdf() {
        let t = "\"libraryfolders\"\n{\n \"0\"\n {\n  \"path\"\t\t\"D:\\\\Steam Games\"\n }\n}";
        assert_eq!(vdf_values(t, "path"), ["D:\\Steam Games"]);
    }
    #[test]
    fn names_come_from_the_folder() {
        for (p, n) in [(r"D:\Games\Deep.Rock.Galactic.v1.40.134249.0-GOG\Deep Rock Galactic\FSD.exe", "Deep Rock Galactic"), (r"D:\Games\Hades.v1.3-GOG\x64\Hades.exe", "Hades"),
            (r"C:\Games\Palworld [Repack]\Pal\Binaries\Win64\Palworld-Win64-Shipping.exe", "Palworld"), (r"E:\Games\celeste.exe", "celeste"), (r"E:\Foo-Win64-Shipping.exe", "Foo"), (r"C:\Program Files\Marvel's Spider-Man 2\Spider-Man2.exe", "Marvel's Spider-Man 2")] {
            assert_eq!(guess_name(p), n);
        }
    }
    #[test]
    fn the_whole_game_folder_is_found() {
        let f = |p: &str| root(&game("Manual", p, "x".into(), p.into(), p.into())).map(|p| p.to_string_lossy().into_owned());
        for (p, r) in [(r"Q:\Games\Desert\bin64\C.exe", Some(r"Q:\Games\Desert")), (r"Q:\Games\Palworld\Pal\Binaries\Win64\P.exe", Some(r"Q:\Games\Palworld")), (r"Q:\Games\celeste.exe", None), (r"Q:\a.exe", None),
            (r"Q:\Games\Pal\Binaries\Win64\P.exe", Some(r"Q:\Games\Pal"))] { assert_eq!(f(p).as_deref(), r, "{p}"); }
    }
    #[test]
    fn finds_the_program_in_a_command() {
        for (c, p) in [(r#""C:\Program Files (x86)\Steam\Steam.exe" -- "%1""#, r"C:\Program Files (x86)\Steam\Steam.exe"), (r#"C:\EA Desktop\EALauncher.exe "%1""#, r"C:\EA Desktop\EALauncher.exe"), (r#""C:\R\Launcher.EXE" "%1"%*"#, r"C:\R\Launcher.EXE")] { assert_eq!(program(c), Some(p)); }
        assert_eq!(program("rundll32"), None);
    }
    #[test]
    fn games_start_the_chosen_way() {
        let l = |id: &str, exe: &str| Game { id: format!("Launcher:{id}"), name: id.into(), store: String::new(), dir: String::new(), launch: exe.into(), exe: exe.into(), anti_cheat: false };
        let all = [l("steam", r"C:\Steam\steam.exe"), l("goggalaxy", r"D:\Galaxy\GalaxyClient.exe")];
        let o = |t: &str, a: &str| Open { target: t.into(), args: a.into() };
        let steam = game("Steam", "42", "S".into(), r"E:\S".into(), "steam://rungameid/42".into());
        let gog = game("GOG", "77", "Hollow".into(), r"E:\My Games\H".into(), r"E:\My Games\H\h.exe".into());
        let own = game("Manual", r"F:\W\w.exe", "W".into(), r"F:\W\w.exe".into(), r"F:\W\w.exe".into());
        let s = |by, launcher: &str, program: &str, args: &str| Start { by, launcher: launcher.into(), program: program.into(), args: args.into() };
        assert_eq!(plan(&steam, &Start::default(), &all, None), Ok((None, o("steam://rungameid/42", ""))));
        assert_eq!(plan(&steam, &s(StartBy::Normal, "", "", " -windowed "), &all, None), Ok((None, o(r"C:\Steam\steam.exe", "-applaunch 42 -windowed"))));
        assert_eq!(plan(&own, &s(StartBy::Normal, "", "", "-dx11"), &all, None), Ok((None, o(r"F:\W\w.exe", "-dx11"))));
        // Galaxy starts its own games. For others it is opened first.
        assert_eq!(plan(&gog, &s(StartBy::Launcher, "Launcher:goggalaxy", "", ""), &all, None), Ok((None, o(r"D:\Galaxy\GalaxyClient.exe", r#"/command=runGame /gameId=77 /path="E:\My Games\H""#))));
        assert_eq!(plan(&own, &s(StartBy::Launcher, "Launcher:goggalaxy", "", "-x"), &all, None), Ok((Some(o(r"D:\Galaxy\GalaxyClient.exe", "")), o(r"F:\W\w.exe", "-x"))));
        // Unless Galaxy has the game under a name of its own.
        assert_eq!(plan(&own, &s(StartBy::Launcher, "Launcher:goggalaxy", "", ""), &all, Some("generic_5")), Ok((Some(o(r"D:\Galaxy\GalaxyClient.exe", "")), o(r"D:\Galaxy\GalaxyClient.exe", r#"/command=runGame /gameId=generic_5 /path="F:\W""#))));
        assert_eq!(plan(&own, &s(StartBy::Program, "", r"C:\T\t.exe", "--run {game}"), &all, None), Ok((None, o(r"C:\T\t.exe", r#"--run "F:\W\w.exe""#))));
        assert!(plan(&own, &s(StartBy::Launcher, "Launcher:gone", "", ""), &all, None).is_err() && plan(&own, &s(StartBy::Program, "", "", ""), &all, None).is_err());
    }
    #[test]
    fn editions_are_the_same_game() {
        for (a, b) in [("Sekiro™: Shadows Die Twice", "Sekiro: Shadows Die Twice - Game of the Year Edition"), ("Grand Theft Auto V Enhanced", "Grand Theft Auto V"), ("The Witcher 3: Wild Hunt — Remastered", "The Witcher 3 Wild Hunt"), ("Red Dead Redemption II: Ultimate Edition", "Red Dead Redemption 2"), ("God of War (2018)", "God of War")] { assert!(same_game(a, b), "{a}"); }
        for (a, b) in [("God of War", "God of War Ragnarök"), ("Far Cry 3", "Far Cry 4"), ("", "")] { assert!(!same_game(a, b), "{a}"); }
    }
    #[test]
    fn matches_whole_folders_only() {
        let g = [game("Epic", "a", "A".into(), r"E:\Games\Fort".into(), String::new())];
        assert!(find(&g, r"e:\games\fort\bin\x.exe").is_some());
        assert!(find(&g, r"E:\Games\Fortnite\x.exe").is_none());
    }
    #[test]
    fn uninstallers_belong_to_the_folder() {
        assert!(same_folder("E:/Games/Some Game\\", Path::new(r"e:\games\some game")));
        assert!(!same_folder(r"H:\Other\Some Game\", Path::new(r"E:\Games\Some Game")));
        assert!(!same_folder("", Path::new("")));
        let c = |s| command(s).unwrap();
        assert_eq!(c(r#""E:\A b\unins000.exe""#), (r"E:\A b\unins000.exe".into(), String::new()));
        assert_eq!(c(r"C:\A b\un.exe /currentuser"), (r"C:\A b\un.exe".into(), "/currentuser".into()));
        assert_eq!(c("MsiExec.exe /X{1}"), ("MsiExec.exe".into(), "/X{1}".into()));
        assert_eq!(command("nothing"), None);
        // Nothing for a folder that does not exist: Windows' own list then.
        assert_eq!(uninstall(&game("Manual", r"Q:\x.exe", "x".into(), r"Q:\x.exe".into(), r"Q:\x.exe".into())), Uninstall::List);
        assert_eq!(uninstall(&game("Steam", "7", "x".into(), String::new(), String::new())), Uninstall::Steam("7".into()));
    }
    #[test]
    fn anti_cheat_names() {
        assert!(uses_anti_cheat("EA SPORTS FC™ 26"));
        assert!(uses_anti_cheat("Fortnite"));
        assert!(!uses_anti_cheat("Trust Fall"));
    }
}
