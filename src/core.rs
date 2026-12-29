//! The always-running part: detects games, samples sensors, runs commands.
use crate::{analysis::{self, Limit, Session}, config::{self, Config}, frames::{FrameSource, Recent}, gaming::{self, Snapshot}, helper::{self, Link}, history::{self, Played}, hitch, library::{self, Game}, network, replay::{self, Recorder}, saves, sensors::Sensors, state::Live, trend, tune, win};
use serde::{Deserialize, Serialize};
use std::{sync::{Arc, Mutex, RwLock, atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed}}, thread, time::{Duration, Instant}};
use windows_sys::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::{PostThreadMessageW, WM_APP}};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Cmd {
    Gaming { on: bool }, Launch { id: String }, SaveReplay, Bench, Overlay, Preview, Help, ShowUi, Quit, Sync, UpdateCheck, Update,
    FlushDns, ReconnectWifi, Rescan, Setup, SetKey { key: String }, NewPhoneCode, Usb,
    Tune { ai: bool }, TuneApply, TuneBack, TuneRestart, TuneSwap, TuneOld, TuneLearn, TuneKey, TuneHide, TuneReady, TuneStop, TuneUndo { id: String }, TuneChat, TuneAnswer { text: String },
    /// Graphics setups and save copies of one game.
    SetupSave { id: String, name: String }, SetupUse { id: String, name: String }, SetupDelete { id: String, name: String },
    /// A list made in the window: id and value of each setting, and the FPS it aims for.
    SetupApply { id: String, name: String, values: Vec<(String, String)>, fps: f32 }, SetupKeep { id: String, name: String, values: Vec<(String, String)>, fps: f32 },
    /// Works out the ready-made setups that are missing.
    SetupFill { id: String },
    SetupAsk { id: String, goal: Option<tune::Goal>, fps: f32, wish: String }, SavesCopy { id: String }, SavesBack { id: String, stamp: String },
    /// Only in the hidden test mode.
    TuneTry { shot: crate::tune::Shot, id: String, exe: String, ai: bool },
    DeleteReport { id: String }, DeleteClip { path: String },
    // Phone remote
    Pinned { index: usize }, OpenUrl { url: String }, Search { text: String }, Media { key: String },
    Mouse { dx: i32, dy: i32 }, Click { right: bool }, Scroll { dy: i32 }, Type { text: String }, Key { key: String },
}

struct Active { snap: Snapshot, auto: bool, since: Instant, seen: bool }

pub struct Core {
    pub cfg: RwLock<Config>,
    pub live: RwLock<Live>,
    pub games: RwLock<Vec<Game>>,
    pub token: String,
    pub port: AtomicU32,
    pub shot: Mutex<Option<Vec<u8>>>,
    pub main_thread: u32,
    pub link: Link,
    pub quitting: AtomicBool,
    active: Mutex<Option<Active>>,
    recorder: Mutex<Option<(String, Arc<Recorder>)>>,
    seen_ui: AtomicU64,
    start: Instant,
    preview: AtomicU64,
    bench: AtomicBool,
    pub(crate) game_front: AtomicBool,
    /// Shown right now. Starts fresh with every game.
    overlay_on: AtomicBool,
    /// A short message over the game, and whether it is good news.
    flash: Mutex<Option<(String, bool, Instant)>>,
    /// The user turned gaming mode off during a game: do not turn it back on.
    declined: AtomicBool,
    /// The game just started from here, which may open behind another window.
    awaited: Mutex<Option<(String, Instant)>>,
    /// The game being tuned.
    /// The stage the card over the game shows, and since when.
    card_seen: Mutex<Option<(crate::tuner::Stage, u8, Instant)>>,
    pub(crate) job: Mutex<Option<crate::tuner::Job>>,
    /// Watches what single settings cost.
    pub(crate) learner: Mutex<Option<crate::learn::Learner>>,
    pub(crate) views: Mutex<crate::views::Waiting>,
}

pub const MSG_CONFIG: u32 = WM_APP + 1;
pub const MSG_QUIT: u32 = WM_APP + 2;
pub const MSG_FLASH: u32 = WM_APP + 3;

pub fn spawn_self(arg: &str) {
    if let Ok(exe) = std::env::current_exe() { let _ = std::process::Command::new(exe).arg(arg).spawn(); }
}

impl Core {
    pub fn new(main_thread: u32) -> Arc<Self> {
        let cfg = Config::load();
        Arc::new(Self { overlay_on: AtomicBool::new(cfg.overlay_auto), flash: Mutex::new(None), games: RwLock::new(library::scan(&cfg)), cfg: RwLock::new(cfg), live: RwLock::default(), token: win::random_token(), port: AtomicU32::new(0), shot: Mutex::new(None), main_thread, link: Link::new(),
            quitting: AtomicBool::new(false), active: Mutex::new(None), recorder: Mutex::new(None), seen_ui: AtomicU64::new(0), start: Instant::now(), preview: AtomicU64::new(0), bench: AtomicBool::new(false),
            game_front: AtomicBool::new(false), declined: AtomicBool::new(false), awaited: Mutex::new(None), card_seen: Mutex::new(None), job: Mutex::new(None), learner: Mutex::new(None), views: Mutex::default() })
    }
    fn now(&self) -> u64 { self.start.elapsed().as_secs() + 100 }
    pub fn touch(&self) { self.seen_ui.store(self.now(), Relaxed); }
    fn watched(&self) -> bool { self.now() - self.seen_ui.load(Relaxed) < 6 }
    pub fn config(&self) -> Config { self.cfg.read().unwrap().clone() }
    pub fn notify(&self, s: impl Into<String>) { let mut l = self.live.write().unwrap(); l.notice = s.into(); l.notice_id += 1; }
    pub fn overlay_visible(&self) -> bool { self.now() < self.preview.load(Relaxed) || self.overlay_on.load(Relaxed) && self.game_front.load(Relaxed) }
    pub fn show_card(&self) { *self.card_seen.lock().unwrap() = None; }
    /// The tuning card, while the game is in front and nobody hid it.
    pub fn card(&self, own: &[&str]) -> Option<crate::tuner::Card> {
        use crate::tuner::Stage;
        if !self.game_front.load(Relaxed) { return None; }
        let l = self.live.read().unwrap();
        if l.tune.stage == Stage::Idle || l.game.as_deref() != Some(&l.tune.game) { return None; }
        let mut seen = self.card_seen.lock().unwrap();
        let since = match *seen { Some((s, r, t)) if s == l.tune.stage && r == l.tune.round => t, _ => { let t = Instant::now(); *seen = Some((l.tune.stage, l.tune.round, t)); t } };
        // Good news leaves by itself; a hidden card has an old date.
        let end = match l.tune.stage { Stage::Done if !l.tune.worse => 90, Stage::Failed => 20, _ => 1800 };
        if since.elapsed().as_secs() >= end { return None; }
        crate::tuner::card(&l.tune, &self.cfg.read().unwrap(), own)
    }
    pub fn flash(&self) -> Option<(String, bool)> { let mut f = self.flash.lock().unwrap(); if f.as_ref().is_some_and(|f| f.2 < Instant::now()) { *f = None; } f.as_ref().map(|f| (f.0.clone(), f.1)) }
    /// Shows a message on the screen itself, for things done by hotkey during a game.
    pub(crate) fn say_on_screen(&self, s: impl Into<String>, good: bool) {
        // Vanta's own window already shows its messages.
        let own = win::process_path(win::foreground_pid()).zip(std::env::current_exe().ok()).is_some_and(|(p, me)| p.eq_ignore_ascii_case(&me.to_string_lossy()));
        if own || !self.cfg.read().unwrap().notices { return; }
        *self.flash.lock().unwrap() = Some((s.into(), good, Instant::now() + Duration::from_secs(4)));
        self.post(MSG_FLASH);
    }
    fn post(&self, msg: u32) { unsafe { PostThreadMessageW(self.main_thread, msg, 0, 0) }; }

    fn close_panel(&self) { use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE}; if let Some(h) = win::own_window("Vanta Help") { unsafe { PostMessageW(h, WM_CLOSE, 0, 0) }; } }

    pub fn set_config(&self, mut new: Config) {
        new.sanitize();
        let old = self.config();
        // These only change through their own commands.
        new.gemini_key = old.gemini_key.clone();
        new.phone_token = old.phone_token.clone();
        new.last_game = old.last_game.clone();
        if new.autostart != old.autostart { if let Ok(exe) = std::env::current_exe() { set_autostart(new.autostart, &exe); } }
        if new.overlay_auto != old.overlay_auto { self.overlay_on.store(new.overlay_auto, Relaxed); }
        *self.cfg.write().unwrap() = new.clone();
        if let Err(e) = new.save() { self.notify(format!("Settings could not be saved: {e}")); }
        if new.manual_games != old.manual_games || new.removed_games != old.removed_games { *self.games.write().unwrap() = library::scan(&new); }
        self.post(MSG_CONFIG);
    }

    /// Slow work runs on its own thread so callers never wait.
    pub fn run(self: &Arc<Self>, cmd: Cmd) {
        let c = self.clone();
        match cmd {
            Cmd::Mouse { .. } | Cmd::Click { .. } | Cmd::Scroll { .. } | Cmd::Type { .. } | Cmd::Key { .. } | Cmd::Media { .. } => self.input(cmd),
            _ => { thread::spawn(move || if let Err(e) = c.exec(cmd) { c.notify(e) }); }
        }
    }

    pub(crate) fn exec(self: &Arc<Self>, cmd: Cmd) -> Result<(), String> {
        match cmd {
            Cmd::Gaming { on: true } => { self.declined.store(false, Relaxed); self.enter(false) }
            Cmd::Gaming { on: false } => { self.declined.store(true, Relaxed); self.leave() }
            Cmd::Launch { id } => self.start_game(&id, true)?,
            Cmd::SaveReplay => {
                let save = || {
                    let r = self.recorder.lock().unwrap().as_ref().map(|r| r.1.clone()).ok_or("Replay runs while gaming mode is on. Turn gaming mode on first.")?;
                    self.say_on_screen("Saving replay", true);
                    let game = self.live.read().unwrap().game.clone().unwrap_or("Desktop".into());
                    let dir = self.cfg.read().unwrap().clips_dir.clone();
                    r.save(&dir, &game)
                };
                match save() {
                    Ok((p, secs)) => {
                        self.live.write().unwrap().clips_rev += 1;
                        crate::pad::buzz(crate::pad::Buzz::Saved, self.config().buzz());
                        self.say_on_screen(format!("Replay saved: last {secs:.0} seconds"), true);
                        self.notify(format!("Replay saved: {}", p.display()));
                    }
                    Err(e) => { self.say_on_screen(format!("Replay not saved. {e}"), false); return Err(e); }
                }
            }
            Cmd::Bench => {
                if self.live.read().unwrap().fps <= 0.0 { return Err("Start a game with FPS showing, then run the benchmark.".into()); }
                let on = !self.bench.fetch_xor(true, Relaxed);
                self.notify(if on { "Benchmark started" } else { "Benchmark stopped" });
            }
            Cmd::Tune { ai } => self.tune(ai)?,
            Cmd::TuneApply => self.tune_restart(crate::tuner::Restart::Apply)?,
            Cmd::TuneBack => self.tune_restart(crate::tuner::Restart::Back)?,
            Cmd::TuneRestart => self.tune_restart(crate::tuner::Restart::Plain)?,
            Cmd::UpdateCheck => self.update_check(true),
            Cmd::Update => self.update_now()?,
            Cmd::TuneSwap => { self.show_card(); if let Err(e) = self.tune_swap() { self.say_on_screen(e.clone(), false); return Err(e); } }
            Cmd::TuneLearn => { self.show_card(); if let Err(e) = self.tune_learn() { self.say_on_screen(e.clone(), false); return Err(e); } }
            Cmd::TuneOld => { self.show_card(); if let Err(e) = self.tune_restart(crate::tuner::Restart::Back) { self.say_on_screen(e.clone(), false); return Err(e); } }
            Cmd::TuneKey => {
                // Without the card in view the key does the plain thing: measure.
                let (seen, t) = (self.card(&[]).is_some(), self.live.read().unwrap().tune.clone());
                self.show_card();
                if let Err(e) = if seen || t.stage.busy() { self.tune_key() } else { self.tune(t.ai) } { self.say_on_screen(e.clone(), false); return Err(e); } }
            Cmd::TuneHide => { let t = self.live.read().unwrap().tune.clone(); *self.card_seen.lock().unwrap() = Some((t.stage, t.round, Instant::now() - Duration::from_secs(3600))); self.post(MSG_FLASH); }
            Cmd::TuneReady => self.tune_ready()?,
            Cmd::TuneStop => self.tune_stop()?,
            Cmd::TuneUndo { id } => self.tune_undo(&id)?,
            Cmd::TuneChat => self.tune_chat()?,
            Cmd::TuneAnswer { text } => self.tune_answer(&text)?,
            Cmd::SetupSave { id, name } => self.setup_save(&id, &name)?,
            Cmd::SetupUse { id, name } => self.setup_use(&id, &name)?,
            Cmd::SetupFill { id } => { let g = self.game(&id)?; if let Ok((_, p)) = self.setup_file(&g) { crate::known::fill(&g, &p, win::screen_hz(0)); } }
            Cmd::SetupApply { id, name, values, fps } => {
                // Saved first, so the AI preset holds what the game gets.
                if name == crate::known::AI { crate::known::revise(&id, &name, &values)?; }
                self.setup_apply(&id, crate::known::Setup { name, fps, values: values.into_iter().map(|v| (v.0, String::new(), v.1)).collect(), ..Default::default() })?;
            }
            Cmd::SetupKeep { id, name, values, fps } => self.setup_keep(&id, &name, values, fps)?,
            Cmd::SetupAsk { id, goal, fps, wish } => self.setup_ask(&id, goal, fps, &wish)?,
            Cmd::SetupDelete { id, name } => crate::known::delete(&id, &name)?,
            Cmd::SavesCopy { id } => { let g = self.game(&id)?; let new = self.copy_saves(&g, "")?; self.notify(if new { "Saves copied" } else { "The newest copy already has these saves" }); }
            Cmd::SavesBack { id, stamp } => {
                let g = self.game(&id)?;
                if self.running(&g).is_some() { return Err("Close the game first. It would write over the saves.".into()); }
                let cfg = self.config();
                let to = saves::find(&g, &crate::known::get(&id).map(|k| k.exe).unwrap_or_default(), &cfg).or_else(|| cfg.save_dirs.get(&id).map(Into::into)).ok_or("The save folder was not found. Choose it first.")?;
                saves::put_back(&id, &to, &stamp, cfg.save_copies as usize)?;
                self.notify("Saves put back. What was there before is in the newest copy.");
            }
            Cmd::TuneTry { shot, id, exe, ai } => crate::tuner::rehearse(self, shot, &id, &exe, ai)?,
            Cmd::Overlay => { self.overlay_on.fetch_xor(true, Relaxed); self.post(MSG_FLASH); }
            Cmd::Preview => self.preview.store(self.now() + 12, Relaxed),
            Cmd::Help => {
                // Grab the game before the panel covers it.
                *self.shot.lock().unwrap() = if self.cfg.read().unwrap().send_screenshot { replay::screenshot() } else { None };
                spawn_self("--help-panel");
            }
            Cmd::ShowUi => spawn_self("--ui"),
            Cmd::Sync => { let g = self.games.read().unwrap().clone(); crate::cloud::sync(&g, &self.config()); }
            Cmd::Quit => {
                // Our windows close as soon as this file is gone. Putting apps back can take longer.
                let _ = std::fs::remove_file(config::data_dir().join("runtime.json"));
                self.close_panel();
                self.leave(); self.quitting.store(true, Relaxed); *self.recorder.lock().unwrap() = None;
                self.post(MSG_QUIT);
            }
            Cmd::FlushDns => self.notify(if network::flush_dns() { "DNS cache cleared" } else { "Windows refused to clear the DNS cache" }),
            Cmd::ReconnectWifi => { let m = network::reconnect_wifi()?; self.notify(m); }
            Cmd::Rescan => { let g = library::scan(&self.config()); self.notify(format!("{} games found", g.len())); *self.games.write().unwrap() = g; }
            Cmd::Setup => {
                self.live.write().unwrap().setting_up = true;
                let r = helper::request_setup(self.config().phone_port);
                self.live.write().unwrap().setting_up = false;
                r?;
                self.link.keep_alive();
                self.notify("Setup finished. Live temperature, FPS and phone control are ready.");
            }
            Cmd::SetKey { key } => {
                let mut c = self.cfg.write().unwrap();
                c.gemini_key = if key.trim().is_empty() { String::new() } else { win::encrypt(key.trim()) };
                c.save().map_err(|e| e.to_string())?;
                drop(c);
                self.notify("Gemini key updated");
            }
            Cmd::NewPhoneCode => {
                let mut c = self.cfg.write().unwrap();
                c.phone_token = win::random_token();
                c.save().map_err(|e| e.to_string())?;
                drop(c);
                self.notify("New code made. Old phones are signed out.");
            }
            Cmd::Usb => {
                let c = self.config();
                if !c.phone { return Err("Turn on phone control first.".into()); }
                let port = format!("tcp:{}", c.phone_port);
                let adb = |a: &[&str]| win::quiet("adb").args(a).output().map_err(|_| "adb was not found. Wi-Fi works without it.".to_string())
                    .and_then(|o| if o.status.success() { Ok(()) } else { Err(format!("USB: {}", String::from_utf8_lossy(&o.stderr).trim())) });
                adb(&["reverse", &port, &port])?;
                adb(&["shell", "am", "start", "-a", "android.intent.action.VIEW", "-d", &format!("http://localhost:{}/#{}", c.phone_port, c.phone_token)])?;
                self.notify("Opened on your phone over USB");
            }
            Cmd::DeleteReport { id } => { analysis::delete_report(&id); self.live.write().unwrap().reports_rev += 1; }
            Cmd::DeleteClip { path } => {
                // Only folders that the gallery itself lists may be removed.
                if !replay::clips(&self.config().clips_dir).iter().any(|c| c.path == path) { return Err("That clip is no longer there.".into()); }
                if !win::recycle(std::path::Path::new(&path)) { return Err("The clip could not be moved to the Recycle Bin.".into()); }
                self.live.write().unwrap().clips_rev += 1;
            }
            Cmd::Pinned { index } => { let p = self.config().pinned.get(index).cloned().ok_or("Shortcut not found.")?; win::shell_open(&p.target, "", false)?; }
            Cmd::OpenUrl { url } => {
                let u = if url.contains("://") { url } else { format!("https://{url}") };
                if !(u.starts_with("https://") || u.starts_with("http://")) || u.contains(char::is_whitespace) { return Err("Only web links can be opened.".into()); }
                win::shell_open(&u, "", false)?;
            }
            Cmd::Search { text } => win::shell_open(&format!("https://www.youtube.com/results?search_query={}", encode(&text)), "", false)?,
            _ => {}
        }
        Ok(())
    }

    fn input(&self, cmd: Cmd) {
        // Simulated input can look like a cheat, so it stops during protected games.
        if self.live.read().unwrap().anti_cheat && self.game_front.load(Relaxed) && !matches!(cmd, Cmd::Media { .. }) {
            return self.notify("Touchpad and keyboard are paused by anti-cheat mode");
        }
        match cmd {
            Cmd::Mouse { dx, dy } => win::mouse(dx.clamp(-500, 500), dy.clamp(-500, 500), 0, MOUSEEVENTF_MOVE),
            Cmd::Click { right } => { let (d, u) = if right { (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP) } else { (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP) }; win::mouse(0, 0, 0, d); win::mouse(0, 0, 0, u); }
            Cmd::Scroll { dy } => win::mouse(0, 0, dy.clamp(-600, 600), MOUSEEVENTF_WHEEL),
            Cmd::Type { text } => win::type_text(&text.chars().take(2000).collect::<String>()),
            Cmd::Key { key } => if let Some(k) = match key.as_str() { "enter" => Some(VK_RETURN), "back" => Some(VK_BACK), "esc" => Some(VK_ESCAPE), "tab" => Some(VK_TAB), "left" => Some(VK_LEFT), "right" => Some(VK_RIGHT), "up" => Some(VK_UP), "down" => Some(VK_DOWN), _ => None } { win::press(k) },
            Cmd::Media { key } => if let Some(k) = match key.as_str() { "play" => Some(VK_MEDIA_PLAY_PAUSE), "next" => Some(VK_MEDIA_NEXT_TRACK), "prev" => Some(VK_MEDIA_PREV_TRACK), "up" => Some(VK_VOLUME_UP), "down" => Some(VK_VOLUME_DOWN), "mute" => Some(VK_VOLUME_MUTE), _ => None } { win::press(k) },
            _ => {}
        }
    }

    /// Opens a game its chosen way. A restart for tuning leaves gaming mode as it is.
    pub(crate) fn start_game(self: &Arc<Self>, id: &str, gaming: bool) -> Result<(), String> {
        // Hidden tests may only start their stand-in, whatever a simulated press hits.
        if std::env::var_os("VANTA_SNAP").is_some() && !self.game(id)?.exe.ends_with("VantaDummy.exe") { return Err("Not in a test.".into()); }
        let g = self.games.read().unwrap().iter().find(|g| g.id == id).cloned().ok_or("Game not found. Rescan the library.")?;
        let cfg = self.config();
        let mut launchers = library::launchers();
        launchers.extend(cfg.own_launchers.iter().map(library::own_launcher));
        let start = cfg.starts.get(id).cloned().unwrap_or_default();
        let key = if start.launcher == "Launcher:goggalaxy" { library::game_exe(&g, &start).and_then(|e| history::galaxy_key(&e)) } else { None };
        let (first, then) = library::plan(&g, &start, &launchers, key.as_deref())?;
        if gaming { self.declined.store(false, Relaxed); self.enter(true); }
        if let Some(l) = first {
            let file = l.target.rsplit('\\').next().unwrap_or_default().to_lowercase();
            let pids = || win::processes().into_iter().filter(|p| p.exe.to_lowercase() == file).map(|p| p.pid).collect::<std::collections::HashSet<_>>();
            if pids().is_empty() {
                self.notify(format!("Opening the launcher, then {}", g.name));
                win::shell_open(&l.target, &l.args, false)?;
                // The game follows once the launcher shows its window, or after 25 seconds.
                let end = Instant::now() + Duration::from_secs(25);
                while Instant::now() < end && win::app_windows(&pids()).is_empty() { thread::sleep(Duration::from_millis(300)); }
                thread::sleep(Duration::from_secs(2));
            }
        }
        win::shell_open(&then.target, &then.args, false)?;
        *self.awaited.lock().unwrap() = Some((id.to_string(), Instant::now()));
        self.notify(format!("Starting {}", g.name));
        Ok(())
    }

    /// Switches Windows settings and reports "on" at once. Closing apps follows in the background.
    fn enter(self: &Arc<Self>, auto: bool) {
        let mut a = self.active.lock().unwrap();
        if let Some(x) = a.as_mut() { if auto { x.since = Instant::now(); } return; }
        let cfg = self.config();
        // The window plays its own sound in step with the animation.
        if !self.watched() { crate::sound::play(crate::sound::Kind::Hit, cfg.level()); crate::pad::buzz(crate::pad::Buzz::On, cfg.buzz()); }
        let (snap, log) = gaming::enter(&cfg);
        *a = Some(Active { snap, auto, since: Instant::now(), seen: false });
        { let mut l = self.live.write().unwrap(); (l.busy, l.gaming, l.log) = (true, true, log); }
        drop(a);
        let c = self.clone();
        thread::spawn(move || c.clear_out(&cfg));
    }
    fn clear_out(&self, cfg: &Config) {
        // Held until done, so turning off waits and can bring everything back.
        let mut a = self.active.lock().unwrap();
        let Some(x) = a.as_mut() else { return };
        let (closed, paused) = thread::scope(|s| {
            let p = s.spawn(|| self.link.pause(&cfg.services));
            (gaming::close_apps(cfg, &mut x.snap), p.join().unwrap_or_default())
        });
        let stuck: Vec<&str> = closed.iter().filter(|x| !x.starts_with("Closed ")).map(|x| x.split(':').next().unwrap_or(x)).collect();
        let n = closed.len() - stuck.len();
        if !stuck.is_empty() { self.notify(format!("Still open: {}. It may have unsaved work.", stuck.join(", "))); }
        else if n + paused.len() > 0 { 
            let count = |n: usize, s: &str| format!("{n} {s}{}", if n == 1 { "" } else { "s" });
            self.notify(match (n, paused.len()) { (n, 0) => format!("Closed {}", count(n, "app")), (0, p) => format!("Paused {}", count(p, "service")), (n, p) => format!("Closed {} and paused {}", count(n, "app"), count(p, "service")) });
         }
        let mut l = self.live.write().unwrap();
        l.busy = false;
        l.log.extend(closed);
        l.log.extend(paused.into_iter().map(|s| format!("Paused {s}")));
    }
    pub fn leave(&self) {
        let mut a = self.active.lock().unwrap();
        let Some(x) = a.take() else { return };
        { let mut l = self.live.write().unwrap(); l.busy = true; l.gaming = false; }
        let cfg = self.config();
        if !self.watched() { crate::sound::play(crate::sound::Kind::Fall, cfg.level()); crate::pad::buzz(crate::pad::Buzz::Off, cfg.buzz()); }
        let mut log: Vec<String> = self.link.resume().into_iter().map(|s| format!("Resumed {s}")).collect();
        log.extend(gaming::leave(x.snap, cfg.reopen.then_some(cfg.reopen_as)));
        let mut l = self.live.write().unwrap();
        (l.busy, l.log) = (false, log);
    }
    /// Windows is shutting down: restore settings but do not reopen apps.
    pub fn leave_for_shutdown(&self) { if let Ok(mut a) = self.active.try_lock() && let Some(x) = a.take() { self.link.resume(); gaming::leave(x.snap, None); } }

    fn sync_recorder(&self, cfg: &Config, on: bool) {
        let sig = format!("{}|{}|{}|{}", cfg.replay_secs, cfg.replay_fps, cfg.replay_quality, cfg.replay_mic);
        let mut r = self.recorder.lock().unwrap();
        let want = on && cfg.replay && !self.quitting.load(Relaxed);
        if r.as_ref().is_some_and(|x| !want || x.0 != sig) { *r = None; }
        if want && r.is_none() { *r = Some((sig, Arc::new(Recorder::start(cfg)))); }
        let s = r.as_ref().map_or("Off".to_string(), |r| r.1.status());
        drop(r);
        self.live.write().unwrap().replay = s;
    }

    pub fn start_threads(self: &Arc<Self>) {
        let c = self.clone();
        thread::spawn(move || {
            // A leftover file means the last session ended badly.
            if let Some(s) = gaming::pending() { let log = { let k = c.config(); gaming::leave(s, k.reopen.then_some(k.reopen_as)) }; c.live.write().unwrap().log = log; c.notify("Restored your PC after an unexpected exit"); }
            history::begin(&c.games.read().unwrap());
            trend::begin(&c.games.read().unwrap());
            c.monitor();
        });
        let c = self.clone();
        thread::spawn(move || c.keep_synced());
        let c = self.clone();
        thread::spawn(move || c.watch_updates());
        let c = self.clone();
        thread::spawn(move || {
            let mut m = network::Monitor::default();
            loop {
                if c.live.read().unwrap().game.is_some() || c.watched() { let n = m.tick(); c.live.write().unwrap().net = n; } else { m = Default::default(); }
                thread::sleep(Duration::from_secs(1));
            }
        });
    }

    /// Keeps the account up to date: soon after a game ends, a few minutes after a change, and once an hour.
    fn keep_synced(self: &Arc<Self>) {
        let (mut last, mut played, mut seen) = (None::<Instant>, false, None);
        loop {
            thread::sleep(Duration::from_secs(20));
            if self.live.read().unwrap().game.is_some() { played = true; continue; }
            if crate::cloud::account().is_none_or(|a| a.expired) { (last, played) = (None, false); continue; }
            let age = last.map_or(u64::MAX, |l| l.elapsed().as_secs());
            // A game's last session is marked as counted by Galaxy 20 seconds after it ends.
            if played { thread::sleep(Duration::from_secs(20)); }
            let state = || (history::History::stamp()[2..4].to_vec(), self.config().portable(), self.config().own_times);
            if played || age > 3600 || age > 300 && seen.as_ref() != Some(&state()) { let _ = self.exec(Cmd::Sync); (last, played, seen) = (Some(Instant::now()), false, Some(state())); }
        }
    }

    fn monitor(self: &Arc<Self>) {
        struct Playing { pid: u32, exe: String, watch: hitch::Watch, game: Game, session: Session, gone: Option<Instant>, log: Played, noted: f32, galaxy: Option<(String, u32)> }
        let (mut sensors, mut src, mut recent) = (Sensors::new(), FrameSource::default(), Recent::default());
        let (mut play, mut bench): (Option<Playing>, Option<Session>) = (None, None);
        // Measuring for tuning, and how long the game has been in front without a frame.
        let (mut tune, mut blind, mut had): (Option<Session>, f32, u64) = (None, 0.0, 0);
        let mut route = tune::Route::default();
        let (mut last_slow, mut last_pid) = (Instant::now() - Duration::from_secs(5), 0);
        let mut looked = Instant::now();
        // While a game restarts for tuning, gaming mode stays exactly as it is until the game is back.
        let mut held: Option<Instant> = None;
        loop {
            let cfg = self.config();
            if crate::tuner::holds(&self.live.read().unwrap()) { held = Some(Instant::now() + Duration::from_secs(240)); }
            else if play.as_ref().is_some_and(|p| p.gone.is_none() && win::is_running(p.pid)) || held.is_some_and(|h| h < Instant::now()) { held = None; }
            let mut pid = win::foreground_pid();
            let front = pid;
            // The same window in front is looked up again now and then: the list of games may have changed.
            if pid != last_pid || play.is_none() && (looked.elapsed().as_secs() >= 5 || self.awaited.lock().unwrap().is_some()) {
                (last_pid, looked) = (pid, Instant::now());
                let owner = |pid| win::process_path(pid).and_then(|p| library::find(&self.games.read().unwrap(), &p).cloned());
                let mut found = owner(pid);
                if found.is_none() && play.is_none() {
                    let mut w = self.awaited.lock().unwrap();
                    if w.as_ref().is_some_and(|w| w.1.elapsed().as_secs() > 120) { *w = None; }
                    if let Some((id, _)) = &*w {
                        // The one with a window is the game, the others are its helpers.
                        let hit = win::processes().into_iter().filter_map(|p| Some((p.pid, owner(p.pid).filter(|g| g.id == *id)?))).find(|(p, _)| !win::app_windows(&[*p].into()).is_empty());
                        if let Some((p, g)) = hit { pid = p; found = Some(g); }
                    }
                }
                if found.is_some() { *self.awaited.lock().unwrap() = None; }
                if let Some(g) = found {
                    match &mut play {
                        // A launcher handing over to the real game keeps the session.
                        Some(p) if p.game.id == g.id => { if p.pid != pid { p.pid = pid; p.exe = win::process_path(pid).unwrap_or(std::mem::take(&mut p.exe)); p.watch = Default::default(); recent = Recent::default(); } p.gone = None; }
                        Some(_) => {}
                        None => {
                            recent = Recent::default();
                            self.overlay_on.store(cfg.overlay_auto, Relaxed);
                            if cfg.last_game != g.id { let mut c = self.cfg.write().unwrap(); c.last_game = g.id.clone(); let _ = c.save(); }
                            let galaxy = history::galaxy_key(&win::process_path(pid).unwrap_or_default()).or_else(|| history::galaxy_key(&g.exe)).map(|k| { let m = history::galaxy_minutes(&k); (k, m) });
                            let log = Played { id: g.id.clone(), name: g.name.clone(), start: history::now(), ..Default::default() };
                            let exe = win::process_path(pid).unwrap_or(g.exe.clone());
                            self.look_at_file(g.clone(), exe.clone());
                            play = Some(Playing { pid, exe, watch: Default::default(), session: Session::new(&g.name, false), game: g, gone: None, log, noted: 0.0, galaxy });
                            if cfg.auto_detect && held.is_none() && !self.declined.load(Relaxed) { let c = self.clone(); thread::spawn(move || c.enter(true)); }
                        }
                    }
                }
            }
            self.game_front.store(play.as_ref().is_some_and(|p| p.pid == front), Relaxed);

            if let Some(p) = &mut play {
                let b = src.poll(&self.link, p.pid);
                if !b.frames.is_empty() {
                    recent.push(&b.frames);
                    if p.pid == front {
                        b.frames.iter().for_each(|&f| p.watch.frame(f));
                        if tune.is_some() { b.frames.iter().for_each(|&f| route.add(f, crate::tuner::secs() / 20.0)); }
                        self.learn_frames(&b.frames);
                    }
                    // A game in the background runs slower, so only play counts for tuning.
                    for s in [Some(&mut p.session), bench.as_mut(), tune.as_mut().filter(|_| p.pid == front)].into_iter().flatten() { b.frames.iter().for_each(|&f| s.frames.add(f)); s.latency(&b.latency); }
                }
                let mut l = self.live.write().unwrap();
                if !b.latency.is_empty() { l.latency = Some(b.latency.iter().sum::<f32>() / b.latency.len() as f32); }
                if !b.frames.is_empty() { l.frame_graph = recent.ms.iter().rev().take(160).rev().copied().collect(); }
            }

            let dt = last_slow.elapsed();
            if dt >= Duration::from_secs(1) {
                last_slow = Instant::now();
                let gaming = self.active.try_lock().map(|a| a.is_some()).unwrap_or(true);
                if play.is_some() || gaming || self.watched() || self.overlay_visible() {
                    self.link.keep_alive();
                    let mut hw = sensors.read();
                    if let Some(t) = self.link.cpu_temp() { hw.cpu_temp = Some(t); }
                    if let Some(g) = win::rehearsal_card() { (hw.gpu, hw.cpu, hw.cpu_max_core) = (Some(g), 40.0, 60.0); }
                    let st = recent.stats();
                    let fps = if play.is_some() { recent.fps() } else { 0.0 };
                    let ping = self.live.read().unwrap().net.ping;
                    if let Some(p) = &mut play { p.session.sample(&hw, fps, ping, dt.as_secs_f32().min(3.0));
                        let file = p.exe.rsplit('\\').next().unwrap_or_default();
                        if let Some(d) = p.watch.tick(file, &hw, fps, p.session.t, p.pid == front) { p.session.drop(d); }
                        // Noted now and then, so a crash loses little.
                        if p.session.t - p.noted >= if p.noted == 0.0 { 60.0 } else { 180.0 } { p.noted = p.session.t; p.log.secs = p.session.t as u32; history::note(&p.log); }
                    }
                    let on = self.bench.load(Relaxed) && play.is_some();
                    match (&mut bench, on) {
                        (None, true) => bench = play.as_ref().map(|p| Session::new(&p.game.name, true)),
                        (Some(b), true) => b.sample(&hw, fps, ping, dt.as_secs_f32().min(3.0)),
                        (Some(_), false) => bench = None,
                        _ => {}
                    }
                    if bench.as_ref().is_some_and(|b| b.t >= cfg.bench_secs as f32) {
                        self.bench.store(false, Relaxed);
                        self.finish(bench.take().unwrap().finish());
                    }
                    let left = match (&mut tune, crate::tuner::measuring(self) && play.is_some()) {
                        (None, true) => { (blind, had) = (0.0, 0); route = Default::default(); tune = play.as_ref().map(|p| Session::new(&p.game.name, true)); None }
                        (Some(s), true) => { if self.game_front.load(Relaxed) { let d = dt.as_secs_f32().min(3.0); if s.frames.count > had { (had, blind) = (s.frames.count, 0.0); s.sample(&hw, fps, ping, d); } else { blind += d; } } Some((crate::tuner::secs() - s.t).max(0.0)) }
                        (Some(_), false) => { tune = None; None }
                        _ => None,
                    };
                    if left == Some(0.0) || tune.is_some() && blind >= 20.0 {
                        // Without frames for so long, there is nothing to measure.
                        let r = tune.take().unwrap().finish();
                        let shot = crate::tune::Shot { fps: if blind >= 20.0 { 0.0 } else { r.fps }, low1: r.low1, cpu: r.cpu, core: r.core, gpu: r.gpu, vram: r.vram_max, vram_total: r.vram_total, hard: route.judge().0, still: route.judge().1 };
                        blind = 0.0;
                        let (c, g, pid) = (self.clone(), play.as_ref().unwrap().game.clone(), play.as_ref().unwrap().pid);
                        thread::spawn(move || c.measured(shot, g, pid));
                        // Looked at again only once that has moved on.
                        thread::sleep(Duration::from_millis(100));
                    }
                    self.tune_watch();
                    self.learn_tick();
                    let mut l = self.live.write().unwrap();
                    if let Some(s) = left { l.tune.left = s; }
                    l.alert = if !cfg.alerts { None } else if hw.cpu_temp.is_some_and(|t| t >= cfg.cpu_alert) { Some(format!("CPU is hot: {:.0}°C", hw.cpu_temp.unwrap())) }
                        else if hw.gpu_temp.is_some_and(|t| t >= cfg.gpu_alert) { Some(format!("GPU is hot: {:.0}°C", hw.gpu_temp.unwrap())) }
                        else { hw.gpu_throttle.clone() };
                    l.bench_left = bench.as_ref().map(|b| (cfg.bench_secs as f32 - b.t).max(0.0));
                    let limit = if fps > 0.0 { analysis::live_limit(&hw) } else { Limit::Unknown };
                    l.bottleneck = match l.bench_left { Some(s) => format!("Benchmark, {s:.0} s left"), None => limit.label().into() };
                    l.hw = hw;
                    l.helper = self.link.alive();
                    l.fps = fps;
                    l.low1 = if play.is_some() { st.low(0.01) } else { 0.0 };
                    l.frame_source = if fps > 0.0 { src.source.into() } else { String::new() };
                    l.game = play.as_ref().map(|p| p.game.name.clone());
                    l.session_secs = play.as_ref().map_or(0.0, |p| p.session.t);
                    l.anti_cheat = match cfg.anti_cheat { config::AntiCheat::On => true, config::AntiCheat::Off => false, config::AntiCheat::Auto => play.as_ref().is_some_and(|p| p.game.anti_cheat) };
                }
                self.sync_recorder(&cfg, gaming);

                if let Some(p) = &mut play {
                    if !win::is_running(p.pid) { p.gone.get_or_insert_with(Instant::now); }
                    // Wait a little: some games restart themselves.
                    if p.gone.is_some_and(|g| g.elapsed().as_secs() >= 6) {
                        let p = play.take().unwrap();
                        last_pid = 0;
                        src.stop();
                        self.link.watch(0);
                        self.bench.store(false, Relaxed);
                        { let mut l = self.live.write().unwrap(); if l.tune.stage.measuring() || l.tune.stage == crate::tuner::Stage::Learn { l.tune.stage = crate::tuner::Stage::Failed; l.tune.note = "The game closed before the measurement was done.".into(); } }
                        self.learn_over();
                        *self.views.lock().unwrap() = Default::default();
                        if held.is_none() { self.declined.store(false, Relaxed); }
                        { let mut l = self.live.write().unwrap(); l.game = None; l.fps = 0.0; l.low1 = 0.0; l.latency = None; l.frame_graph.clear(); }
                        let start = p.log.start;
                        if p.session.t >= 60.0 {
                            let (mut log, galaxy) = (p.log, p.galaxy);
                            log.secs = p.session.t as u32;
                            history::note(&log);
                            // Galaxy writes its own count a moment after the game closes.
                            if let Some((key, before)) = galaxy { thread::spawn(move || { thread::sleep(Duration::from_secs(20)); if history::galaxy_minutes(&key) > before { log.counted = true; history::note(&log); } }); }
                        }
                        if p.session.t >= 60.0 {
                            let r = p.session.finish();
                            self.after(p.game, p.exe, start, &r);
                            if cfg.save_reports { self.finish(r); }
                        }
                    }
                }
                if let Ok(mut a) = self.active.try_lock() && let Some(x) = a.as_mut() {
                    x.seen |= play.is_some();
                    // Launched from here but the game never appeared: undo after five minutes.
                    let done = cfg.auto_off && play.is_none() && held.is_none() && (x.seen || x.auto && x.since.elapsed().as_secs() > 300);
                    drop(a);
                    if done { let c = self.clone(); thread::spawn(move || c.leave()); }
                }
            }
            // Idle costs one foreground check per second.
            thread::sleep(Duration::from_millis(if play.is_some() { 250 } else { 1000 }));
        }
    }

    pub(crate) fn game(&self, id: &str) -> Result<Game, String> { self.games.read().unwrap().iter().find(|g| g.id == id).cloned().ok_or_else(|| "This game is not on the Games page.".into()) }
    /// The process of this game, if it is open.
    pub(crate) fn running(&self, g: &Game) -> Option<u32> { let one = [g.clone()]; win::processes().iter().map(|p| p.pid).find(|&p| win::process_path(p).is_some_and(|x| library::find(&one, &x).is_some())) }
    fn copy_saves(&self, g: &Game, exe: &str) -> Result<bool, String> {
        let cfg = self.config();
        let exe = if exe.is_empty() { crate::known::get(&g.id).map(|k| k.exe).unwrap_or_default() } else { exe.into() };
        let from = saves::find(g, &exe, &cfg).ok_or("The save folder was not found. Choose it on the game's page.")?;
        saves::keep(&g.id, &from, cfg.save_copies as usize)
    }
    /// After a game: its FPS goes into the history, its saves are copied.
    fn after(self: &Arc<Self>, g: Game, exe: String, start: i64, r: &analysis::Report) {
        trend::add(&g, &exe, start, r);
        let shot = tune::Shot::from(r);
        let c = self.clone();
        thread::spawn(move || {
            // Some games still write for a moment after their window is gone.
            thread::sleep(Duration::from_secs(5));
            // Not finding a folder is no reason to interrupt: the game's page says so.
            if let Some(p) = c.settings_of(&g, &exe) { crate::known::ended(&g.id, &p, shot); crate::known::fill(&g, &p, win::screen_hz(0)); }
            let cfg = c.config();
            if cfg.save_backup && saves::find(&g, &exe, &cfg).is_some() && let Err(e) = c.copy_saves(&g, &exe) {
                // The same trouble is told once, not after every session.
                static TOLD: Mutex<Vec<String>> = Mutex::new(vec![]);
                let mut told = TOLD.lock().unwrap();
                if told.contains(&g.id) { return; }
                told.push(g.id.clone());
                c.notify(format!("{}: {e}", g.name));
            }
        });
    }
    /// Right after a start: did an update change the settings file?
    fn look_at_file(self: &Arc<Self>, g: Game, exe: String) {
        let c = self.clone();
        thread::spawn(move || if let Some(p) = c.settings_of(&g, &exe) {
            let (k, news) = crate::known::check(&g.id, &exe, &p);
            crate::known::begin(&g.id, &p);
            if k.updated { tune::diary(&format!("{}: updated. {}", g.name, k.text().unwrap_or("The settings file still fits.".into()))); }
            if news && let Some(s) = k.text() { c.say_on_screen(if k.stop { "Game updated: Vanta does not know its settings file any more" } else { "Game updated: some settings are gone from its file" }, false); c.notify(format!("{}: {s}", g.name)); }
        });
    }

    fn finish(&self, r: analysis::Report) {
        match analysis::save_report(&r) {
            Ok(()) => { self.live.write().unwrap().reports_rev += 1; self.notify(format!("{} report ready: {:.0} FPS average", r.game, r.fps)); }
            Err(e) => self.notify(format!("Report could not be saved: {e}")),
        }
    }
}

pub fn encode(s: &str) -> String { s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect() }

pub fn set_autostart(on: bool, exe: &std::path::Path) {
    const RUN: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let mut c = win::quiet("reg");
    if on { c.args(["add", RUN, "/v", "Vanta", "/t", "REG_SZ", "/f", "/d"]).arg(format!("\"{}\" --background", exe.display())); } else { c.args(["delete", RUN, "/v", "Vanta", "/f"]); }
    let _ = c.status();
}
