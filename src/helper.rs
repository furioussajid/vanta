//! The small admin helper. Windows only gives CPU temperature and frame timing
//! to administrators, so one approved copy in Program Files reads them and passes
//! numbers to the normal app through shared memory. It accepts no commands beyond
//! "watch this process" and "pause these services" from the fixed list below.
use crate::{frames::{Batch, Columns}, win::{self, Shared, wide}};
use libloading::Library;
use serde::{Deserialize, Serialize};
use std::{ffi::c_void, fs, io::{BufRead, BufReader}, path::PathBuf, process::{Child, Stdio}, ptr::null, sync::Mutex, thread, time::{Duration, Instant}};
use windows_sys::Win32::System::Services::*;

const MAGIC: u32 = 0x4154_4e56;
pub const VERSION: u32 = 1;
const NAME: &str = r"Local\VantaLink";
const TASK: &str = "Vanta Helper";
const RING: u32 = 8192;
const RING_AT: usize = 1024;
const SIZE: usize = RING_AT + RING as usize * 12;
// Header offsets. The app writes the first group, the helper the second.
const CORE_PID: usize = 8;
const CORE_BEAT: usize = 12;
const GAME: usize = 16;
const WANT_PAUSED: usize = 20;
const BEAT: usize = 64;
const TEMP: usize = 68;
const HEAD: usize = 72;
const PAUSED: usize = 76;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Service { pub name: String, pub label: String, pub why: String, pub suggested: bool, pub running: bool }
/// Safe to pause for a while. Update, security, audio and network services are left out on purpose.
const SERVICES: &[(&str, &str, &str, bool)] = &[
    ("WSearch", "Windows Search", "Reads your files in the background to index them", true),
    ("SysMain", "SysMain (Superfetch)", "Preloads apps and can keep the disk busy", true),
    ("DoSvc", "Delivery Optimization", "Shares Windows updates over your internet connection", true),
    ("BITS", "Background transfers", "Downloads for Windows and other apps", true),
    ("DiagTrack", "Telemetry", "Sends usage data to Microsoft", true),
    ("MapsBroker", "Offline maps", "Updates downloaded maps", true),
    ("Spooler", "Printing", "Only pause this if you will not print while playing", false),
];
fn mask(names: &[String]) -> u32 { SERVICES.iter().enumerate().filter(|(_, s)| names.iter().any(|n| n == s.0)).fold(0, |m, (i, _)| m | 1 << i) }
fn labels(m: u32) -> Vec<&'static str> { SERVICES.iter().enumerate().filter(|(i, _)| m >> i & 1 == 1).map(|(_, s)| s.1).collect() }

struct Sc(SC_HANDLE);
impl Drop for Sc { fn drop(&mut self) { if !self.0.is_null() { unsafe { CloseServiceHandle(self.0) }; } } }
fn service(name: &str, access: u32) -> Option<Sc> {
    unsafe {
        let m = Sc(OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT));
        if m.0.is_null() { return None; }
        let s = Sc(OpenServiceW(m.0, wide(name).as_ptr(), access));
        (!s.0.is_null()).then_some(s)
    }
}
fn running(name: &str) -> bool {
    let Some(s) = service(name, SERVICE_QUERY_STATUS) else { return false };
    unsafe { let mut st: SERVICE_STATUS = std::mem::zeroed(); QueryServiceStatus(s.0, &mut st) != 0 && st.dwCurrentState == SERVICE_RUNNING }
}
pub fn services() -> Vec<Service> {
    SERVICES.iter().map(|s| Service { name: s.0.into(), label: s.1.into(), why: s.2.into(), suggested: s.3, running: running(s.0) }).collect()
}
fn stop(name: &str) -> bool {
    let Some(s) = service(name, SERVICE_STOP) else { return false };
    unsafe { let mut st: SERVICE_STATUS = std::mem::zeroed(); ControlService(s.0, SERVICE_CONTROL_STOP, &mut st) != 0 }
}
fn start(name: &str) -> bool { service(name, SERVICE_START).is_some_and(|s| unsafe { StartServiceW(s.0, 0, null()) != 0 }) }

// ---- app side -------------------------------------------------------------
pub fn install_dir() -> PathBuf { PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default()).join("Vanta") }
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
pub struct Installed { version: u32, port: u16, exe: String }
pub fn installed() -> Option<Installed> { serde_json::from_slice(&fs::read(install_dir().join("setup.json")).ok()?).ok() }
/// Setup must run again after an update, a move or a port change.
pub fn ready(port: u16) -> bool {
    installed() == Some(Installed { version: VERSION, port, exe: std::env::current_exe().unwrap_or_default().to_string_lossy().into() })
}

pub struct Link { m: Option<Shared>, state: Mutex<(u32, Instant, Instant, u32)> }
impl Link {
    pub fn new() -> Self {
        // A copy that runs with test data must not take the helper away from the real one.
        let m = Shared::create(if std::env::var_os("VANTA_DATA").is_some() { r"Local\VantaLinkTest" } else { NAME }, SIZE);
        if let Some(m) = &m { m.put_u32(4, VERSION); m.put_u32(CORE_PID, std::process::id()); m.put_u32(GAME, 0); m.put_u32(WANT_PAUSED, 0); m.put_u32(TEMP, f32::NAN.to_bits()); m.put_u32(0, MAGIC); }
        let old = Instant::now() - Duration::from_secs(60);
        let head = m.as_ref().map_or(0, |m| m.u32(HEAD));
        Self { state: Mutex::new((m.as_ref().map_or(0, |m| m.u32(BEAT)), old, old, head)), m }
    }
    /// Call about once a second while live data is wanted. Starts the helper if needed.
    pub fn keep_alive(&self) {
        let Some(m) = &self.m else { return };
        m.put_u32(CORE_BEAT, m.u32(CORE_BEAT).wrapping_add(1));
        // Another copy of Vanta was here and is gone. The helper stops at once while its number stands there.
        let (owner, me) = (m.u32(CORE_PID), std::process::id());
        if owner != me && !win::is_running(owner) { m.put_u32(CORE_PID, me); }
        let mut s = self.state.lock().unwrap();
        let b = m.u32(BEAT);
        if b != s.0 { s.0 = b; s.1 = Instant::now(); }
        if s.1.elapsed().as_secs() >= 4 && s.2.elapsed().as_secs() >= 12 && installed().is_some_and(|i| i.version == VERSION) {
            s.2 = Instant::now();
            let _ = win::quiet("schtasks").args(["/run", "/tn", TASK]).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        }
    }
    pub fn alive(&self) -> bool {
        let Some(m) = &self.m else { return false };
        let mut s = self.state.lock().unwrap();
        let b = m.u32(BEAT);
        if b != s.0 { s.0 = b; s.1 = Instant::now(); }
        s.1.elapsed().as_secs() < 4
    }
    pub fn cpu_temp(&self) -> Option<f32> { if !self.alive() { return None; } Some(self.m.as_ref()?.f32(TEMP)).filter(|t| (1.0..130.0).contains(t)) }
    pub fn watch(&self, pid: u32) { if let Some(m) = &self.m && m.u32(GAME) != pid { m.put_u32(GAME, pid); } }
    pub fn frames(&self, pid: u32) -> Batch {
        let mut b = Batch::default();
        let Some(m) = &self.m else { return b };
        let mut s = self.state.lock().unwrap();
        let head = m.u32(HEAD);
        // Fell behind by more than the ring holds: skip to what is still there.
        if head.wrapping_sub(s.3) > RING / 2 { s.3 = head.wrapping_sub(RING / 2); }
        while s.3 != head {
            let e = RING_AT + (s.3 % RING) as usize * 12;
            if m.u32(e) == pid { b.frames.push(m.f32(e + 4)); let l = m.f32(e + 8); if l > 0.0 { b.latency.push(l); } }
            s.3 = s.3.wrapping_add(1);
        }
        b
    }
    /// Pauses the chosen services and returns the ones that really stopped.
    pub fn pause(&self, names: &[String]) -> Vec<&'static str> {
        let Some(m) = &self.m else { return vec![] };
        let want = mask(names);
        if want == 0 || !installed().is_some_and(|i| i.version == VERSION) { return vec![]; }
        m.put_u32(WANT_PAUSED, want);
        for i in 0..50 { if i % 5 == 0 { self.keep_alive(); } if i > 8 && self.alive() && m.u32(PAUSED) != 0 { break; } thread::sleep(Duration::from_millis(200)); }
        thread::sleep(Duration::from_millis(600));
        labels(m.u32(PAUSED))
    }
    pub fn resume(&self) -> Vec<&'static str> {
        let Some(m) = &self.m else { return vec![] };
        let was = labels(m.u32(PAUSED));
        m.put_u32(WANT_PAUSED, 0);
        self.keep_alive();
        was
    }
}

// ---- helper side ----------------------------------------------------------
type H = *mut c_void;
struct CpuTemp { lib: Library, h: H, intel: bool, tjmax: f32 }
impl CpuTemp {
    fn new() -> Option<Self> {
        // Taken from our own location: environment variables can be changed without admin rights.
        let pf = std::env::current_exe().ok()?.parent()?.parent()?.to_path_buf();
        let vendor = std::arch::x86_64::__cpuid(0).ebx;
        let intel = vendor == u32::from_le_bytes(*b"Genu");
        let blob = fs::read(std::env::current_exe().ok()?.parent()?.join("tools").join(if intel { "IntelMSR.bin" } else { "AMDFamily17.bin" })).ok()?;
        unsafe {
            let lib = Library::new(pf.join("PawnIO").join("PawnIOLib.dll")).ok()?;
            let mut h = std::ptr::null_mut();
            if lib.get::<unsafe extern "system" fn(*mut H) -> i32>(b"pawnio_open").ok()?(&mut h) < 0 { return None; }
            if lib.get::<unsafe extern "system" fn(H, *const u8, usize) -> i32>(b"pawnio_load").ok()?(h, blob.as_ptr(), blob.len()) < 0 { return None; }
            let mut t = Self { lib, h, intel, tjmax: 100.0 };
            // MSR_TEMPERATURE_TARGET holds the CPU's own limit in bits 16 to 23.
            if intel { t.tjmax = Some((t.call(b"ioctl_read_msr\0", 0x1a2)? >> 16 & 0xff) as f32).filter(|v| (50.0..=130.0).contains(v))?; }
            Some(t)
        }
    }
    fn call(&self, name: &[u8], arg: u64) -> Option<u64> {
        let (mut out, mut n) = (0u64, 0usize);
        unsafe {
            let f = self.lib.get::<unsafe extern "system" fn(H, *const u8, *const u64, usize, *mut u64, usize, *mut usize) -> i32>(b"pawnio_execute").ok()?;
            (f(self.h, name.as_ptr(), &arg, 1, &mut out, 1, &mut n) >= 0).then_some(out)
        }
    }
    fn read(&self) -> Option<f32> {
        if self.intel {
            // IA32_PACKAGE_THERM_STATUS: degrees below the limit, bits 16 to 22.
            let v = self.call(b"ioctl_read_msr\0", 0x1b1)?;
            Some(self.tjmax - (v >> 16 & 0x7f) as f32)
        } else {
            // Zen: SMN register 0x59800, 0.125 degree steps, some ranges shifted by 49.
            let v = self.call(b"ioctl_read_smn\0", 0x59800)?;
            let t = (v >> 21 & 0x7ff) as f32 * 0.125;
            Some(if v & (1 << 19) != 0 { t - 49.0 } else { t })
        }
    }
}

struct Present { child: Child, pid: u32 }
impl Drop for Present { fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); } }
fn presentmon(pid: u32) -> Option<Present> {
    let exe = std::env::current_exe().ok()?.parent()?.join("tools").join("PresentMon.exe");
    let mut child = win::quiet(exe).args(["--process_id", &pid.to_string(), "--output_stdout", "--no_console_stats", "--session_name", "VantaFrames", "--stop_existing_session", "--terminate_on_proc_exit"])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let out = child.stdout.take()?;
    thread::spawn(move || {
        let Some(m) = Shared::open(NAME, true) else { return };
        let mut cols = None;
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let Some(c) = &cols else { cols = Columns::parse(&line); continue };
            if let (Some(ms), l) = Columns::row(c, &line) {
                let head = m.u32(HEAD);
                let e = RING_AT + (head % RING) as usize * 12;
                m.put_u32(e, pid);
                m.put_u32(e + 4, ms.to_bits());
                m.put_u32(e + 8, l.unwrap_or(0.0).to_bits());
                // Published last, so the reader never sees half an entry.
                std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
                m.put_u32(HEAD, head.wrapping_add(1));
            }
        }
    });
    Some(Present { child, pid })
}

pub fn run() {
    // Kept on disk so that services come back even if the helper itself was killed.
    let Some(home) = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.to_path_buf())) else { return };
    let file = home.join("paused.json");
    let mut paused: Vec<String> = fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let restore = |p: &mut Vec<String>| { for n in p.drain(..) { if SERVICES.iter().any(|s| s.0 == n) { start(&n); } } let _ = fs::remove_file(&file); };
    let Some(m) = Shared::open(NAME, true).filter(|m| m.u32(0) == MAGIC && m.u32(4) == VERSION) else { return restore(&mut paused) };
    let core = m.u32(CORE_PID);
    let cpu = CpuTemp::new();
    let (mut pm, mut failed): (Option<Present>, u32) = (None, 0);
    let (mut beat, mut quiet) = (0, Instant::now());
    while win::is_running(core) && m.u32(CORE_PID) == core {
        let b = m.u32(CORE_BEAT);
        if b != beat { beat = b; quiet = Instant::now(); }
        if quiet.elapsed().as_secs() > 45 { break; }
        m.put_u32(TEMP, cpu.as_ref().and_then(|c| c.read()).unwrap_or(f32::NAN).to_bits());
        let game = m.u32(GAME);
        if pm.as_ref().is_some_and(|p| p.pid != game) { pm = None; }
        if let Some(p) = &mut pm && !matches!(p.child.try_wait(), Ok(None)) { failed = game; pm = None; }
        if game != 0 && pm.is_none() && failed != game && win::is_running(game) { pm = presentmon(game); }
        let want = m.u32(WANT_PAUSED);
        if want == 0 && !paused.is_empty() { restore(&mut paused); }
        for (_, s) in SERVICES.iter().enumerate().filter(|(i, _)| want >> i & 1 == 1) {
            if !paused.iter().any(|p| p == s.0) && running(s.0) {
                paused.push(s.0.into());
                let _ = fs::write(&file, serde_json::to_vec(&paused).unwrap_or_default());
                if !stop(s.0) { paused.pop(); let _ = fs::write(&file, serde_json::to_vec(&paused).unwrap_or_default()); }
            }
        }
        m.put_u32(PAUSED, mask(&paused));
        m.put_u32(BEAT, m.u32(BEAT).wrapping_add(1));
        thread::sleep(Duration::from_millis(500));
    }
    restore(&mut paused);
    m.put_u32(PAUSED, 0);
}

// ---- setup ----------------------------------------------------------------
/// Asks Windows for permission, then runs `--setup` as administrator.
pub fn request_setup(port: u16) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let user = format!(r"{}\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default());
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let r = unsafe { ShellExecuteW(std::ptr::null_mut(), wide("runas").as_ptr(), wide(&exe.to_string_lossy()).as_ptr(), wide(&format!("--setup \"{user}\" {port}")).as_ptr(), null(), 0) } as isize;
    if r <= 32 { return Err("Setup was cancelled. Nothing was changed.".into()); }
    for _ in 0..90 { thread::sleep(Duration::from_millis(500)); if ready(port) { return Ok(()); } }
    let why = fs::read_to_string(install_dir().join("setup-error.txt")).unwrap_or_default();
    Err(format!("Setup did not finish. {}", why.trim()))
}

pub fn setup(user: &str, port: u16) {
    let dir = install_dir();
    let log = dir.join("setup-error.txt");
    let r = (|| -> Result<(), String> {
        let e = |e: std::io::Error| e.to_string();
        let exe = std::env::current_exe().map_err(e)?;
        fs::create_dir_all(dir.join("tools")).map_err(e)?;
        let _ = fs::remove_file(dir.join("setup.json"));
        let _ = fs::remove_file(&log);
        let _ = win::quiet("schtasks").args(["/end", "/tn", TASK]).status();
        let mut copied = Err("copy failed".to_string());
        for _ in 0..20 { copied = fs::copy(&exe, dir.join("vanta.exe")).map(|_| ()).map_err(e); if copied.is_ok() { break; } thread::sleep(Duration::from_millis(250)); }
        copied?;
        for f in ["PresentMon.exe", "IntelMSR.bin", "AMDFamily17.bin"] { fs::copy(crate::frames::tool(f).ok_or(format!("{f} is missing"))?, dir.join("tools").join(f)).map_err(e)?; }
        let q = |s: &str| s.replace('\'', "''");
        let script = format!("$ErrorActionPreference='Stop'; \
            $a=New-ScheduledTaskAction -Execute '{helper}' -Argument '--helper'; \
            $p=New-ScheduledTaskPrincipal -UserId '{user}' -LogonType Interactive -RunLevel Highest; \
            $s=New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -Priority 5; \
            Register-ScheduledTask -TaskName '{TASK}' -Action $a -Principal $p -Settings $s -Force | Out-Null; \
            Get-NetFirewallRule -DisplayName 'Vanta phone control' -ErrorAction SilentlyContinue | Remove-NetFirewallRule; \
            Get-NetFirewallApplicationFilter -Program '{core}' -ErrorAction SilentlyContinue | Get-NetFirewallRule | Remove-NetFirewallRule; \
            New-NetFirewallRule -DisplayName 'Vanta phone control' -Direction Inbound -Action Allow -Protocol TCP -LocalPort {port} -RemoteAddress LocalSubnet -Program '{core}' -Profile Any | Out-Null",
            helper = q(&dir.join("vanta.exe").to_string_lossy()), user = q(user), core = q(&exe.to_string_lossy()));
        let o = win::quiet("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).output().map_err(e)?;
        if !o.status.success() { return Err(String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("PowerShell failed").to_string()); }
        fs::write(dir.join("setup.json"), serde_json::to_vec(&Installed { version: VERSION, port, exe: exe.to_string_lossy().into() }).unwrap_or_default()).map_err(e)
    })();
    if let Err(e) = r { let _ = fs::write(log, e); }
}

/// Takes out everything `setup` added.
pub fn remove() {
    let _ = win::quiet("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &format!("Stop-ScheduledTask -TaskName '{TASK}' -ErrorAction SilentlyContinue; Unregister-ScheduledTask -TaskName '{TASK}' -Confirm:$false -ErrorAction SilentlyContinue; Remove-NetFirewallRule -DisplayName 'Vanta phone control' -ErrorAction SilentlyContinue")]).status();
    thread::sleep(Duration::from_secs(1));
    for f in ["setup.json", "vanta.exe", "setup-error.txt", "tools/PresentMon.exe", "tools/IntelMSR.bin", "tools/AMDFamily17.bin"] { let _ = fs::remove_file(install_dir().join(f)); }
    let _ = fs::remove_dir(install_dir().join("tools"));
    let _ = fs::remove_dir(install_dir());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_listed_services_map_to_bits() {
        assert_eq!(mask(&["WinDefend".into(), "wuauserv".into()]), 0);
        assert_eq!(labels(mask(&["SysMain".into(), "WSearch".into()])), ["Windows Search", "SysMain (Superfetch)"]);
    }
}
