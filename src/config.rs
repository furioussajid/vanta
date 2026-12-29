//! User settings, stored as JSON in %APPDATA%\Vanta.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{fs, io, path::PathBuf};

pub fn data_dir() -> PathBuf {
    // VANTA_DATA lets tests run without touching the real profile.
    let dir = std::env::var_os("VANTA_DATA").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Vanta")
    });
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn load<T: DeserializeOwned>(name: &str) -> Option<T> {
    let path = data_dir().join(name);
    let b = fs::read(&path).ok()?;
    let v = serde_json::from_slice(&b).ok();
    // A damaged file is kept beside the new one, instead of being lost with the next save.
    if v.is_none() && !b.is_empty() { let bad = path.with_extension("bad.json"); if !bad.exists() { let _ = fs::write(bad, b); } }
    v
}

/// Writes through a temp file so a crash cannot leave half a file behind.
pub fn save<T: Serialize>(name: &str, value: &T) -> io::Result<()> {
    let path = data_dir().join(name);
    // Two threads or two parts of Vanta may save at the same moment, so each writes to a file of its own.
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let tmp = path.with_extension(format!("{}-{}.tmp", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let done = (|| {
        let mut f = fs::File::create(&tmp)?;
        io::Write::write_all(&mut f, &serde_json::to_vec_pretty(value)?)?;
        // On the drive before the old one is replaced, or a power cut leaves an empty file.
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &path)
    })();
    if done.is_err() { let _ = fs::remove_file(&tmp); }
    done
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum ThemeKind { Minimal, Neon, Glass }

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum FontKind { Mix, Segoe, Outfit, Sora, Grotesk }

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum OverlayStyle { Minimal, Compact, Full }

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum OverlayEngine { Auto, Window, Rtss }

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Corner { TopLeft, TopRight, BottomLeft, BottomRight }

/// Where the last game's wide picture is shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Backdrop { Off, Home, All }

/// How apps look when gaming mode opens them again.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum ReopenAs { Minimized, AsBefore }

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum AntiCheat { Auto, On, Off }

/// What tuning a game goes for: looks at up to 60 FPS, the screen's speed up to 100, or its full speed.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Aim { Looks, Balanced, Speed }

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct CloseApp {
    /// Executable name, for example `chrome.exe`.
    pub exe: String,
    /// End the app even if it says it has unsaved work.
    #[serde(default)]
    pub force: bool,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ManualGame { pub name: String, pub exe: String }

/// A game taken off the Games page. It stays installed.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Removed { pub id: String, pub name: String }

/// What a click on a game opens.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Serialize, Deserialize)]
pub enum StartBy { #[default] Normal, Game, Launcher, Program }

#[derive(Clone, PartialEq, Default, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Start {
    pub by: StartBy,
    /// Id of the launcher that goes first.
    pub launcher: String,
    /// The game's own file, or the other program. Empty: worked out from the game.
    pub program: String,
    pub args: String,
}

/// Play time typed in by the user, true at that moment. Later sessions are added.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct OwnTime { pub minutes: u32, pub at: i64 }

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Pinned { pub name: String, pub target: String }

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub theme: ThemeKind,
    pub accent: [u8; 3],
    pub font: FontKind,
    pub anti_cheat: AntiCheat,
    pub auto_detect: bool,
    pub autostart: bool,
    pub set_power: bool,
    pub set_game_mode: bool,
    pub disable_dvr: bool,
    pub close_apps: bool,
    pub apps: Vec<CloseApp>,
    pub reopen: bool,
    pub reopen_as: ReopenAs,
    pub auto_off: bool,
    /// Windows services to pause, by service name.
    pub services: Vec<String>,
    pub sound: bool,
    pub volume: f32,
    pub motion: bool,
    pub last_game: String,
    pub backdrop: Backdrop,
    pub backdrop_strength: f32,
    pub ui_scale: f32,
    pub home_numbers: bool,
    pub notices: bool,
    pub quit_on_close: bool,
    /// Look for missing game pictures on the web.
    pub art_web: bool,
    pub save_reports: bool,
    /// Copy a game's saves when it closes, and how many copies to keep.
    pub save_backup: bool,
    pub save_copies: u32,
    /// Names the user gave to the computers of the account, by id.
    pub computer_names: std::collections::BTreeMap<String, String>,
    /// Save folders chosen by hand, by game id.
    pub save_dirs: std::collections::BTreeMap<String, String>,
    pub alerts: bool,
    /// Overlay items the user turned off, by the names in `OVERLAY_ITEMS`.
    pub overlay_hide: Vec<String>,
    pub net_tune: bool,
    /// The overlay opens by itself with each game. Otherwise it waits for its hotkey.
    pub overlay_auto: bool,
    pub overlay_style: OverlayStyle,
    pub overlay_engine: OverlayEngine,
    pub overlay_corner: Corner,
    pub overlay_opacity: f32,
    pub overlay_scale: f32,
    pub overlay_in_clips: bool,
    pub cpu_alert: f32,
    pub gpu_alert: f32,
    pub replay: bool,
    pub replay_secs: u32,
    pub replay_fps: u32,
    /// NVENC-style constant quality: lower is better and bigger.
    pub replay_quality: u32,
    pub replay_mic: bool,
    pub clips_dir: String,
    pub bench_secs: u32,
    pub key_overlay: String,
    pub key_replay: String,
    pub key_help: String,
    pub key_bench: String,
    pub key_tune: String,
    /// These work while a game runs, or only while the card over the game offers them.
    pub key_learn: String,
    pub key_apply: String,
    pub key_back: String,
    pub key_hide: String,
    pub tune_aim: Aim,
    /// Work the window with a controller.
    pub pad: bool,
    /// Strength of its vibration, 0 is off.
    pub rumble: f32,
    /// Look for new versions once a day.
    pub updates: bool,
    pub phone: bool,
    pub phone_port: u16,
    pub phone_token: String,
    pub pinned: Vec<Pinned>,
    pub manual_games: Vec<ManualGame>,
    pub removed_games: Vec<Removed>,
    /// Start choices by game id. Games that start the normal way are not listed.
    pub starts: std::collections::BTreeMap<String, Start>,
    /// Play time set by hand, by game id.
    pub own_times: std::collections::BTreeMap<String, OwnTime>,
    /// Two letters for the country whose Steam prices are shown. Empty: the one set in Windows.
    pub price_region: String,
    /// Ids of the launchers on the Games page.
    pub launchers: Vec<String>,
    /// Launchers added by hand.
    pub own_launchers: Vec<ManualGame>,
    /// Encrypted for this Windows user with DPAPI.
    pub gemini_key: String,
    pub gemini_model: String,
    pub hints_only: bool,
    pub send_screenshot: bool,
}

impl Default for Config {
    fn default() -> Self {
        let videos = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Videos").join("Vanta");
        Self {
            theme: ThemeKind::Neon, accent: [0, 229, 255], font: FontKind::Mix, anti_cheat: AntiCheat::Auto, auto_detect: true, autostart: false,
            set_power: true, set_game_mode: true, disable_dvr: true, close_apps: true, apps: vec![], reopen: true, reopen_as: ReopenAs::Minimized, auto_off: true, services: vec![], sound: true, volume: 1.0, motion: true, last_game: String::new(), net_tune: true,
            backdrop: Backdrop::Off, backdrop_strength: 0.6, ui_scale: 1.0, home_numbers: true, notices: true, quit_on_close: false, art_web: true, save_reports: true, save_backup: true, save_copies: 5, save_dirs: Default::default(), computer_names: Default::default(), alerts: true, overlay_hide: vec![],
            overlay_auto: false, overlay_style: OverlayStyle::Full, overlay_engine: OverlayEngine::Auto, overlay_corner: Corner::TopLeft,
            overlay_opacity: 0.8, overlay_scale: 1.0, overlay_in_clips: false, cpu_alert: 90.0, gpu_alert: 84.0,
            replay: true, replay_secs: 30, replay_fps: 60, replay_quality: 24, replay_mic: true, clips_dir: videos.to_string_lossy().into(),
            bench_secs: 60, key_overlay: "Alt+F9".into(), key_replay: "Alt+F10".into(), key_help: "Alt+F11".into(), key_bench: "Alt+F8".into(), key_tune: "Alt+F7".into(), key_learn: "Ctrl+Alt+F7".into(), key_apply: "Alt+F5".into(), key_back: "Alt+Shift+F5".into(), key_hide: "Alt+F6".into(), tune_aim: Aim::Balanced,
            pad: true, rumble: 0.7, updates: true, phone: false, phone_port: 47800, phone_token: String::new(),
            pinned: vec![
                Pinned { name: "WhatsApp".into(), target: "whatsapp:".into() },
                Pinned { name: "YouTube".into(), target: "https://www.youtube.com".into() },
                Pinned { name: "Discord".into(), target: "discord:".into() },
            ],
            manual_games: vec![], removed_games: vec![], starts: Default::default(), own_times: Default::default(), price_region: String::new(), launchers: ["com.epicgames.launcher", "steam", "goggalaxy"].map(|l| format!("Launcher:{l}")).into(), own_launchers: vec![], gemini_key: String::new(), gemini_model: "gemini-flash-latest".into(), hints_only: false, send_screenshot: true,
        }
    }
}

pub const OVERLAY_ITEMS: &[&str] = &["1% low", "Frame graph", "CPU", "GPU", "RAM", "VRAM", "Delay", "Ping", "Limit"];

/// Settings that only make sense on the computer they were made on.
const LOCAL: &[&str] = &["phone_token", "phone_port", "gemini_key", "last_game", "clips_dir", "pinned", "manual_games", "removed_games", "starts", "own_times", "save_dirs", "computer_names", "launchers", "own_launchers", "autostart"];
impl Config {
    pub fn shows(&self, item: &str) -> bool { !self.overlay_hide.iter().any(|x| x == item) }
    pub fn region(&self) -> String {
        let ok = |s: &str| s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic());
        Some(self.price_region.to_uppercase()).filter(|r| ok(r)).or_else(|| crate::win::reg_string(false, r"Control Panel\International\Geo", "Name").filter(|r| ok(r))).unwrap_or_else(|| "US".into())
    }
    /// Sound level, 0 when sound is off.
    pub fn level(&self) -> f32 { if self.sound { self.volume } else { 0.0 } }
    /// Strength of the controller's vibration, 0 when it is not used.
    pub fn buzz(&self) -> f32 { if self.pad { self.rumble } else { 0.0 } }
    /// Default settings, keeping what the user added: games, apps, keys and folders.
    pub fn reset(&self) -> Self {
        let c = self.clone();
        Self { apps: c.apps, services: c.services, last_game: c.last_game, clips_dir: c.clips_dir, phone: c.phone, phone_port: c.phone_port, phone_token: c.phone_token, pinned: c.pinned, manual_games: c.manual_games, removed_games: c.removed_games, starts: c.starts, own_times: c.own_times, save_dirs: c.save_dirs, computer_names: c.computer_names, price_region: c.price_region, launchers: c.launchers, own_launchers: c.own_launchers, gemini_key: c.gemini_key, gemini_model: c.gemini_model, autostart: c.autostart, ..Self::default() }
    }
    /// The settings another computer can use. Secrets, folders and games stay behind.
    pub fn portable(&self) -> serde_json::Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        if let Some(o) = v.as_object_mut() { for k in LOCAL { o.remove(*k); } }
        v
    }
    /// Takes over another computer's settings. What belongs to this one stays.
    pub fn adopt(&self, other: &serde_json::Value) -> Option<Self> {
        let mut v = serde_json::to_value(self).ok()?;
        let o = v.as_object_mut()?;
        for (k, x) in other.as_object()?.iter().filter(|(k, _)| !LOCAL.contains(&k.as_str())) { o.insert(k.clone(), x.clone()); }
        let mut c: Self = serde_json::from_value(v).ok()?;
        c.sanitize();
        Some(c)
    }
    pub fn load() -> Self {
        let mut c: Config = load("config.json").unwrap_or_default();
        // Games added before names were guessed from the folder still carry the file name.
        for m in &mut c.manual_games { if std::path::Path::new(&m.exe).file_stem().is_some_and(|s| s.to_string_lossy() == m.name) { m.name = crate::library::guess_name(&m.exe); } }
        if c.phone_token.len() < 32 { c.phone_token = crate::win::random_token(); let _ = c.save(); }
        c.sanitize();
        c
    }
    pub fn save(&self) -> io::Result<()> { save("config.json", self) }
    pub fn sanitize(&mut self) {
        self.replay_secs = self.replay_secs.clamp(10, 120);
        self.replay_fps = self.replay_fps.clamp(30, 120);
        self.replay_quality = self.replay_quality.clamp(15, 35);
        self.save_copies = self.save_copies.clamp(1, 20);
        self.bench_secs = self.bench_secs.clamp(10, 600);
        self.overlay_opacity = self.overlay_opacity.clamp(0.2, 1.0);
        self.overlay_scale = self.overlay_scale.clamp(0.7, 2.0);
        self.volume = self.volume.clamp(0.0, 1.0);
        self.backdrop_strength = self.backdrop_strength.clamp(0.1, 1.0);
        self.ui_scale = self.ui_scale.clamp(0.8, 1.4);
        if self.phone_port < 1024 { self.phone_port = 47800; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saves_at_the_same_moment_do_not_collide() {
        let name = format!("test-save-{}.json", std::process::id());
        std::thread::scope(|s| for i in 0..8 { let n = &name; s.spawn(move || for k in 0..20 { save(n, &vec![i * 100 + k; 500]).unwrap(); let v: Vec<i32> = load(n).unwrap(); assert!(v.len() == 500 && v.iter().all(|x| *x == v[0])); }); });
        // A damaged file is not thrown away.
        fs::write(data_dir().join(&name), b"{ half").unwrap();
        assert!(load::<Vec<i32>>(&name).is_none());
        let bad = data_dir().join(&name).with_extension("bad.json");
        assert_eq!(fs::read(&bad).unwrap(), b"{ half");
        let _ = (fs::remove_file(bad), fs::remove_file(data_dir().join(&name)));
    }
}
