//! Turns gaming mode on and off. Everything changed is written to disk first,
//! so the PC can be restored even after a crash or power cut.
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use crate::{config::{self, Config, ReopenAs}, network, win};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, time::{Duration, Instant}};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const BAR: &str = r"Software\Microsoft\GameBar";
const STORE: &str = r"System\GameConfigStore";
const DVR: &str = r"Software\Microsoft\Windows\CurrentVersion\GameDVR";
const FILE: &str = "restore.json";

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Closed {
    pub exe: String, pub target: String, pub args: String, pub minimized: bool,
    /// It had no window, only a tray icon.
    #[serde(default)]
    pub tray: bool,
    /// Its windows as they were. Empty when it only sat in the tray.
    #[serde(default)]
    pub windows: Vec<win::Place>,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub plan: Option<String>,
    /// Plan and its earlier Wi-Fi power saving value.
    pub wifi: Option<(String, u32)>,
    /// Path, name and earlier value. `None` means it did not exist.
    pub reg: Vec<(String, String, Option<u32>)>,
    pub closed: Vec<Closed>,
}

/// Never closed, even if someone adds them to the list by hand.
const PROTECTED: &[&str] = &["system", "registry", "smss.exe", "csrss.exe", "wininit.exe", "winlogon.exe", "services.exe", "lsass.exe", "svchost.exe", "explorer.exe",
    "dwm.exe", "fontdrvhost.exe", "sihost.exe", "ctfmon.exe", "taskhostw.exe", "runtimebroker.exe", "shellexperiencehost.exe", "startmenuexperiencehost.exe",
    "searchapp.exe", "searchhost.exe", "textinputhost.exe", "applicationframehost.exe", "audiodg.exe", "conhost.exe", "msmpeng.exe", "nissrv.exe", "securityhealthservice.exe",
    "nvcontainer.exe", "nvdisplay.container.exe", "easyanticheat.exe", "easyanticheat_eos.exe", "beservice.exe", "vgc.exe", "vgtray.exe", "eaanticheat.gameservice.exe",
    "steam.exe", "steamwebhelper.exe", "epicgameslauncher.exe", "epicwebhelper.exe", "eadesktop.exe", "eabackgroundservice.exe", "galaxyclient.exe", "galaxyclientservice.exe", "galaxyclient helper.exe", "ubisoftconnect.exe", "upc.exe", "battle.net.exe", "riotclientservices.exe", "rockstarservice.exe", "vanta.exe", "ffmpeg.exe", "presentmon.exe",
    "msiafterburner.exe", "rtss.exe", "rtsshooksloader64.exe", "encoderserver.exe", "encoderserver64.exe",
    // Shared by many apps: closing it would break ones you kept open.
    "msedgewebview2.exe"];
pub fn is_protected(exe: &str) -> bool { PROTECTED.contains(&exe.to_lowercase().as_str()) }

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunningApp { pub exe: String, pub mb: u32, pub count: u32, pub window: bool, pub advice: Advice, pub why: String }

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Advice { Close, Unsure, Keep }

/// Small programs that other apps start by themselves. Never reopened on their own.
const PARTS: &[&str] = &["crashpad_handler", "vctip"];

/// Apps with nothing to save: media, chat, downloads, updaters. Safe to end even if they refuse to close.
fn holds_no_work(exe: &str) -> bool {
    let (a, why) = advise(exe, 0);
    let n = exe.to_lowercase();
    a == Advice::Close && (n == "powertoys.exe" || ["Video", "Messages", "Downloads", "Updater"].iter().any(|w| why.starts_with(w))) || why.starts_with("Part of")
}

/// Whether an app is worth closing while playing, and why.
pub fn advise(exe: &str, mb: u32) -> (Advice, &'static str) {
    use Advice::*;
    let n = exe.to_lowercase();
    let n = n.trim_end_matches(".exe");
    if PARTS.contains(&n) || n.starts_with("powertoys.") || n == "stremio-runtime" { return (Keep, "Part of another app and closes with it"); }
    let has = |l: &[&str]| l.iter().any(|x| n == *x || x.len() > 5 && n.starts_with(x));
    if has(&["discord", "ts3client_win64", "teamspeak", "obs64", "streamlabs obs"]) { return (Keep, "Voice chat or streaming, often used while playing"); }
    if has(&["icue", "lghub", "lghub_agent", "razer synapse", "razersynapse", "razerappengine", "steelseriesgg", "steelseriesengine", "corsair", "logioptionsplus", "armourycrate"]) { return (Keep, "Runs your mouse, keyboard or headset"); }
    if has(&["nvidia overlay", "nvidia app", "radeonsoftware", "soundswitch", "rtkngui64", "nahimic", "voicemeeter", "fancontrol", "lively", "ds4windows", "sunshine", "apollo"]) { return (Keep, "Graphics, sound or controller tool"); }
    if has(&["tailscale", "cloudflare warp", "warp-svc", "nordvpn", "protonvpn", "mullvad vpn", "radminvpn", "rvrvpngui", "blackbox"]) { return (Keep, "Network or system tool"); }
    if has(&["claude", "codex", "node", "python", "pythonw", "cargo", "rustc", "docker desktop", "com.docker.backend", "powershell", "windowsterminal", "agy"]) { return (Unsure, "May be running a task for you"); }
    if has(&["chrome", "msedge", "firefox", "brave", "opera", "opera_gx", "vivaldi", "arc"]) { return (Close, "Browser: your tabs come back afterwards"); }
    if has(&["stremio", "vlc", "spotify", "netflix", "itunes", "applemusic", "plex"]) { return (Close, "Video or music in the background"); }
    if has(&["whatsapp", "telegram", "slack", "ms-teams", "teams", "zoom", "skype", "signal", "phoneexperiencehost", "outlook", "olk", "thunderbird"]) { return (Close, "Messages: can pop up and use memory"); }
    if has(&["onedrive", "dropbox", "googledrivefs", "megasync", "icloud", "icloudservices", "nextcloud"]) { return (Close, "Syncs files: uses disk and internet"); }
    if has(&["misterdownloadmanager", "idman", "qbittorrent", "utorrent", "bittorrent", "transmission-qt", "fdm", "jdownloader2"]) { return (Close, "Downloads: raises your ping"); }
    if has(&["adobe", "creative cloud", "ccxprocess", "cclibrary", "coresync", "acrotray", "googleupdate", "updater", "jusched", "ccleaner"]) { return (Close, "Updater or background service"); }
    if has(&["powertoys", "everything", "flow.launcher", "notion", "evernote", "obsidian", "grammarly", "sharex"]) { return (Close, "Desktop tool you will not need in a game"); }
    if has(&["code", "cursor", "antigravity", "devenv", "idea64", "pycharm64", "photoshop", "blender", "winword", "excel", "powerpnt"]) { return (Unsure, "Heavy, but save your work first"); }
    if mb >= 300 { (Unsure, "Uses a lot of memory") } else { (Unsure, "") }
}

/// Apps the user could choose to close, biggest first.
pub fn running_apps() -> Vec<RunningApp> {
    let windows = win::windows_by_pid();
    let sys = std::env::var("SystemRoot").unwrap_or_default().to_lowercase();
    let mut map = std::collections::HashMap::<String, RunningApp>::new();
    for p in win::processes() {
        if is_protected(&p.exe) { continue; }
        // No path means Windows will not let us touch it either.
        let Some(path) = win::process_path(p.pid) else { continue };
        if path.to_lowercase().starts_with(&sys) { continue; }
        let a = map.entry(p.exe.to_lowercase()).or_insert(RunningApp { exe: p.exe.clone(), mb: 0, count: 0, window: false, advice: Advice::Unsure, why: String::new() });
        a.mb += (win::process_memory(p.pid) >> 20) as u32;
        a.count += 1;
        a.window |= windows.get(&p.pid).is_some_and(|w| w.iter().any(|x| x.1));
    }
    let mut v: Vec<_> = map.into_values().collect();
    for a in &mut v { let (x, w) = advise(&a.exe, a.mb); a.advice = x; a.why = w.into(); }
    v.sort_by(|a, b| b.mb.cmp(&a.mb));
    v
}

fn set(snap: &mut Snapshot, path: &str, name: &str, v: u32) {
    let old = win::reg_dword(path, name);
    if old != Some(v) { snap.reg.push((path.into(), name.into(), old)); }
}

pub fn pending() -> Option<Snapshot> { config::load(FILE) }

/// Returns what happened, one line per step.
pub fn enter(cfg: &Config) -> (Snapshot, Vec<String>) {
    ROUND.fetch_add(1, Relaxed);
    let (mut s, mut log) = (Snapshot::default(), vec![]);
    if cfg.set_power { s.plan = win::power_plan().filter(|p| *p != win::HIGH_PERFORMANCE).map(|p| format!("{p:032x}")); }
    let mut want = vec![];
    if cfg.set_game_mode { want.push((BAR, "AutoGameModeEnabled", 1)); }
    if cfg.disable_dvr { want.extend([(STORE, "GameDVR_Enabled", 0), (DVR, "AppCaptureEnabled", 0)]); }
    for (p, n, v) in &want { set(&mut s, p, n, *v); }
    let plan = if cfg.set_power { Some(win::HIGH_PERFORMANCE) } else { win::power_plan() };
    if cfg.net_tune && let Some(p) = plan { s.wifi = win::wifi_saving(p).filter(|v| *v != 0).map(|v| (format!("{p:032x}"), v)); }
    if let Err(e) = config::save(FILE, &s) {
        log.push(format!("Stopped: could not save restore data ({e}). Nothing was changed."));
        return (Snapshot::default(), log);
    }

    if cfg.net_tune {
        if let Some((_, _)) = &s.wifi { win::set_wifi_saving(plan.unwrap_or_default(), 0); log.push("Wi-Fi power saving off".into()); }
        network::flush_dns();
    }
    if cfg.set_power {
        log.push(if win::set_power_plan(win::HIGH_PERFORMANCE) { "High performance power plan on".into() } else { "This PC has no High performance plan, so the plan was left alone".into() });
    }
    for (p, n, v) in want { win::set_reg_dword(p, n, Some(v)); }
    if cfg.set_game_mode { log.push("Windows Game Mode on".into()); }
    if cfg.disable_dvr { log.push("Game DVR background recording off".into()); }
    (s, log)
}

/// Closes the chosen apps, all at the same time. Runs after gaming mode already counts as on.
pub fn close_apps(cfg: &Config, s: &mut Snapshot) -> Vec<String> {
    if !cfg.close_apps { return vec![]; }
    // An app started by another chosen app comes back with it, so only the parent is reopened.
    let all = win::processes();
    let name = |pid: u32| all.iter().find(|p| p.pid == pid).map(|p| p.exe.as_str());
    let listed = |exe: &str| cfg.apps.iter().any(|a| a.exe.eq_ignore_ascii_case(exe));
    let part = |exe: &str| PARTS.contains(&exe.to_lowercase().trim_end_matches(".exe"))
        || all.iter().filter(|p| p.exe.eq_ignore_ascii_case(exe)).any(|p| name(p.parent).is_some_and(|n| !n.eq_ignore_ascii_case(exe) && listed(n)));
    let todo: Vec<_> = cfg.apps.iter().filter(|a| !is_protected(&a.exe)).filter_map(|a| Some((a, plan_close(&a.exe)?))).collect();
    // Recorded before closing, so a crash in between still reopens them.
    s.closed = todo.iter().filter(|(a, _)| !part(&a.exe)).map(|(_, c)| c.clone()).collect();
    let _ = config::save(FILE, s);
    let done: Vec<_> = std::thread::scope(|sc| {
        let jobs: Vec<_> = todo.iter().map(|(a, _)| sc.spawn(|| close(&a.exe, a.force || holds_no_work(&a.exe)))).collect();
        jobs.into_iter().map(|j| j.join().unwrap_or(Err("could not be closed".into()))).collect()
    });
    todo.iter().zip(done).map(|((a, _), r)| match r {
        Ok(()) => format!("Closed {}", a.exe),
        Err(e) => { s.closed.retain(|c| c.exe != a.exe); let _ = config::save(FILE, s); format!("{}: {e}", a.exe) }
    }).collect()
}

fn pids(exe: &str) -> Vec<win::Proc> { win::processes().into_iter().filter(|p| p.exe.eq_ignore_ascii_case(exe)).collect() }

/// Goes up each time gaming mode starts, so an earlier clean-up stops touching windows.
static ROUND: AtomicU32 = AtomicU32::new(0);

/// Clean-ups still running. Vanta waits for them before it quits.
static SETTLING: AtomicU32 = AtomicU32::new(0);
pub fn settling() -> bool { SETTLING.load(Relaxed) > 0 }

/// What has been done to one reopened window.
#[derive(Default)]
struct Seen { times: u8, users: bool, since: Option<Instant>, closed: bool }

/// Apps ignore the request to start quietly, so each window is put right as it appears.
/// An app that only sat in the tray goes back there; others are minimized or put back in place.
fn settle(mut list: Vec<Closed>) {
    let (round, start) = (ROUND.load(Relaxed), Instant::now());
    // Per app: when its first window came.
    let mut first: Vec<Option<Instant>> = vec![None; list.len()];
    let mut seen = std::collections::HashMap::<isize, Seen>::new();
    let mut touched = Instant::now() - Duration::from_secs(60);
    win::user_acted();
    while start.elapsed().as_secs() < 60 && ROUND.load(Relaxed) == round {
        if win::user_acted() { touched = Instant::now(); }
        let all = win::processes();
        let mut waiting = false;
        for (c, first) in list.iter_mut().zip(&mut first) {
            // Browsers and chat apps can show more windows well after the first one.
            if first.is_some_and(|f| f.elapsed().as_secs() >= if c.minimized { 25 } else { 6 }) { continue; }
            // Started straight into the tray: no window will come.
            if c.tray && first.is_none() && start.elapsed().as_secs() >= 15 { continue; }
            waiting = true;
            let ids = family(&all, &c.exe);
            if ids.is_empty() {
                // Closing its window ended the app, so it does not live in the tray after all.
                if c.tray && first.is_some() { c.tray = false; *first = None; let _ = win::shell_open(&c.target, &c.args, true); }
                continue;
            }
            for (h, now) in win::app_windows(&ids) {
                let fresh = first.get_or_insert_with(Instant::now).elapsed().as_secs() < 3;
                let e = seen.entry(h).or_default();
                if e.users { continue; }
                if c.minimized {
                    // A window in front right after a click or key press was opened by the user.
                    // While the app is still starting it is the app itself.
                    if !fresh && !now.min && touched.elapsed().as_millis() < 700 && win::in_front(h) { e.users = true; continue; }
                    if !now.min && e.times < 30 { e.times += 1; win::minimize(h); }
                    // The close button is how a tray app is sent to the tray. It gets a moment to finish starting.
                    if c.tray && !e.closed && e.since.get_or_insert_with(Instant::now).elapsed().as_millis() >= 1200 { e.closed = true; win::ask_close(h); }
                } else if e.times == 0 {
                    e.times = 1;
                    // With several windows, which is which cannot be known, so the app decides.
                    if let [was] = c.windows[..] && was != now && !was.min { win::put_back(h, was); }
                }
            }
        }
        if !waiting { break; }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The app's processes and the ones they started. Some apps draw their window from a helper process.
fn family(all: &[win::Proc], exe: &str) -> HashSet<u32> {
    let mut ids: HashSet<u32> = all.iter().filter(|p| p.exe.eq_ignore_ascii_case(exe)).map(|p| p.pid).collect();
    if ids.is_empty() { return ids; }
    loop {
        let more: Vec<u32> = all.iter().filter(|p| ids.contains(&p.parent) && !ids.contains(&p.pid) && !is_protected(&p.exe)).map(|p| p.pid).collect();
        if more.is_empty() { return ids; }
        ids.extend(more);
    }
}

/// How the app itself starts quietly, if that is known: from its own Windows start-up entry, or by name.
fn quiet_args(exe: &str, path: &str) -> Option<String> {
    if exe.eq_ignore_ascii_case("wallpaper64.exe") || exe.eq_ignore_ascii_case("wallpaper32.exe") { return Some("-silent".into()); }
    win::run_entries().into_iter().find_map(|c| startup_args(&c, path))
}
/// The part after the program in a start-up command, if it is this program.
fn startup_args(command: &str, path: &str) -> Option<String> {
    let c = command.trim();
    let (p, rest) = match c.strip_prefix('"') { Some(r) => r.split_once('"')?, None => { let n = path.len(); (c.get(..n)?, c.get(n..)?) } };
    (p.eq_ignore_ascii_case(path) && !rest.trim().is_empty()).then(|| rest.trim().into())
}

/// Works out how to start the app again. `None` if it is not running.
fn plan_close(exe: &str) -> Option<Closed> {
    let ps = pids(exe);
    let ids: HashSet<u32> = ps.iter().map(|p| p.pid).collect();
    let root = ps.iter().find(|p| !ids.contains(&p.parent)).or(ps.first())?;
    let windows: Vec<win::Place> = win::app_windows(&family(&win::processes(), exe)).into_iter().map(|w| w.1).collect();
    let target = match win::app_id(root.pid) {
        Some(id) => format!(r"shell:AppsFolder\{id}"),
        None => win::process_path(root.pid)?,
    };
    // Browsers bring back every tab with this switch.
    let browser = ["chrome.exe", "msedge.exe", "brave.exe", "vivaldi.exe", "opera.exe"].contains(&exe.to_lowercase().as_str());
    let tray = windows.is_empty();
    let args = if browser { "--restore-last-session".into() } else if tray { quiet_args(exe, &target).unwrap_or_default() } else { String::new() };
    Some(Closed { exe: exe.into(), target, args, minimized: windows.iter().all(|w| w.min), tray, windows })
}

/// Asks an app to close the way Windows does at shutdown, so it can save its state.
fn close(exe: &str, force: bool) -> Result<(), String> {
    let ids: Vec<u32> = pids(exe).iter().map(|p| p.pid).collect();
    let windows = win::windows_by_pid();
    let list: Vec<isize> = ids.iter().filter_map(|p| windows.get(p)).flatten().map(|w| w.0).collect();
    const CLOSE_APP: isize = 1; // ENDSESSION_CLOSEAPP
    let ask = |h: isize, msg, w| unsafe {
        let mut r = 0;
        let ok = SendMessageTimeoutW(h as _, msg, w, CLOSE_APP, SMTO_ABORTIFHUNG, 1500, &mut r);
        ok != 0 && r != 0
    };
    // Always asked, even when the answer does not matter: some apps note here that this is not a crash.
    let agreed = list.iter().fold(true, |ok, &h| (ask(h, WM_QUERYENDSESSION, 0) || unsafe { IsWindow(h as _) } == 0) && ok);
    if !force && !agreed {
        return Err("left open because it may have unsaved work".into());
    }
    for &h in &list { ask(h, WM_ENDSESSION, 1); }
    let wait = |ms| { let end = Instant::now() + Duration::from_millis(ms); while Instant::now() < end && ids.iter().any(|&p| win::is_running(p)) { std::thread::sleep(Duration::from_millis(50)); } };
    wait(1200);
    // Tray apps such as Wallpaper Engine leave only when their hidden window is closed.
    if ids.iter().any(|&p| win::is_running(p)) { for &h in &list { win::ask_close(h); } wait(1800); }
    // Everything agreed to close, so ending leftover background processes is safe.
    for p in pids(exe) { win::terminate(p.pid); }
    std::thread::sleep(Duration::from_millis(150));
    if pids(exe).iter().any(|p| win::is_running(p.pid)) { Err("could not be closed. It may be running as administrator".into()) } else { Ok(()) }
}

pub fn leave(s: Snapshot, reopen: Option<ReopenAs>) -> Vec<String> {
    let mut log = vec![];
    if let Some(p) = s.plan.as_deref().and_then(|p| u128::from_str_radix(p, 16).ok()) && win::set_power_plan(p) { log.push("Power plan restored".into()); }
    if let Some((p, v)) = &s.wifi && let Ok(p) = u128::from_str_radix(p, 16) { win::set_wifi_saving(p, *v); }
    for (p, n, v) in &s.reg { win::set_reg_dword(p, n, *v); }
    if !s.reg.is_empty() { log.push("Windows settings restored".into()); }
    if let Some(how) = reopen {
        let mut back: Vec<Closed> = s.closed.iter().filter(|c| pids(&c.exe).is_empty()).cloned().collect();
        if how == ReopenAs::Minimized { back.iter_mut().for_each(|c| c.minimized = true); }
        if !back.is_empty() { let b = back.clone(); SETTLING.fetch_add(1, Relaxed); std::thread::spawn(move || { settle(b); SETTLING.fetch_sub(1, Relaxed); }); }
        for c in &back {
            log.push(match win::shell_open(&c.target, &c.args, c.minimized) { Ok(()) => format!("Reopened {}", c.exe), Err(e) => e });
        }
    }
    let _ = std::fs::remove_file(config::data_dir().join(FILE));
    if log.is_empty() { log.push("Nothing needed restoring".into()); }
    log
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_entries_give_quiet_arguments() {
        let p = r"C:\Apps\Mister Download Manager\mdm.exe";
        assert_eq!(startup_args(r#""C:\Apps\Mister Download Manager\mdm.exe" /startup"#, p).as_deref(), Some("/startup"));
        assert_eq!(startup_args(r"c:\apps\mister download manager\MDM.exe --hidden", p).as_deref(), Some("--hidden"));
        assert_eq!((startup_args(r#""C:\Other\mdm.exe" /startup"#, p), startup_args(r#""C:\Apps\Mister Download Manager\mdm.exe""#, p)), (None, None));
    }
    #[test]
    fn helpers_count_as_the_app() {
        let p = |pid, parent, exe: &str| win::Proc { pid, parent, exe: exe.into() };
        let all = [p(1, 0, "explorer.exe"), p(2, 1, "wallpaper64.exe"), p(3, 2, "wallpaperui.exe"), p(4, 3, "wallpaperui.exe"), p(5, 1, "chrome.exe")];
        assert_eq!(family(&all, "Wallpaper64.exe"), HashSet::from([2, 3, 4]));
    }
    #[test]
    fn advice_is_sensible() {
        assert_eq!(advise("chrome.exe", 900).0, Advice::Close);
        assert_eq!(advise("WhatsApp.Root.exe", 200).0, Advice::Close);
        assert_eq!(advise("PowerToys.PowerLauncher.exe", 40).0, Advice::Keep);
        assert_eq!(advise("PowerToys.exe", 40).0, Advice::Close);
        assert_eq!(advise("Discord.exe", 400).0, Advice::Keep);
        assert_eq!(advise("iCUE.exe", 200).0, Advice::Keep);
        assert_eq!(advise("Archiver.exe", 20).0, Advice::Unsure);
        assert!(holds_no_work("stremio.exe") && holds_no_work("WhatsApp.Root.exe"));
        assert!(!holds_no_work("WINWORD.EXE") && !holds_no_work("chrome.exe") && !holds_no_work("Obsidian.exe"));
        assert!(is_protected("MsMpEng.exe") && is_protected("svchost.exe"));
    }
}
