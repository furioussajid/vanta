//! Puts Vanta on this PC like any other app: own folder, Start menu, Windows' list of apps.
//! Needs no administrator rights. The admin helper has its own setup in `helper.rs`.
use crate::{config, core, helper, win::{self, quiet, wide}};
use std::{fs, os::windows::process::CommandExt, path::{Path, PathBuf}, process::Stdio, thread, time::Duration};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const ENTRY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Vanta";

pub fn dir() -> PathBuf { PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Programs").join("Vanta") }
/// This copy is the installed one.
pub fn here() -> bool { std::env::current_exe().is_ok_and(|e| e.parent().is_some_and(|p| p.to_string_lossy().eq_ignore_ascii_case(&dir().to_string_lossy()))) }

fn message(text: &str, kind: u32) -> i32 { unsafe { MessageBoxW(std::ptr::null_mut(), wide(text).as_ptr(), wide("Vanta").as_ptr(), kind | MB_SETFOREGROUND) } }

/// An .ico file may simply hold a PNG picture.
fn icon() -> Option<Vec<u8>> {
    let mut out = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_raw(256, 256, crate::tray::icon_rgba(256))?.write_to(&mut out, image::ImageFormat::Png).ok()?;
    let png = out.into_inner();
    // Header, then one entry. A size of 0 means 256.
    let mut f = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
    f.extend((png.len() as u32).to_le_bytes());
    f.extend(22u32.to_le_bytes());
    f.extend(png);
    Some(f)
}

fn powershell(script: &str) -> Result<(), String> {
    let o = quiet("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &format!("$ErrorActionPreference='Stop'; {script}")]).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if o.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("PowerShell failed").into()) }
}
fn link(place: &str) -> String { format!("$l=Join-Path ([Environment]::GetFolderPath('{place}')) 'Vanta.lnk'") }

fn shortcut(place: &str) -> Result<(), String> {
    let q = |p: PathBuf| p.to_string_lossy().replace('\'', "''");
    powershell(&format!("{}; $s=(New-Object -ComObject WScript.Shell).CreateShortcut($l); $s.TargetPath='{}'; $s.WorkingDirectory='{}'; $s.IconLocation='{}'; $s.Description='Gaming mode, overlay and replays'; $s.Save()", link(place), q(dir().join("vanta.exe")), q(dir()), q(dir().join("vanta.ico"))))
}
pub fn desktop_shortcut() -> Result<(), String> { shortcut("Desktop") }

/// Asks a running Vanta to quit, so apps and services are put back first.
pub fn quit_running() {
    let Some(rt) = config::load::<serde_json::Value>("runtime.json") else { return };
    let _ = crate::assistant::agent(5).post(format!("http://127.0.0.1:{}/api/cmd", rt["port"])).header("X-Vanta", rt["token"].as_str().unwrap_or_default()).send_json(&core::Cmd::Quit);
    for _ in 0..150 { if !crate::tray::running() { break; } thread::sleep(Duration::from_millis(200)); }
    // Open windows notice it a little later, minimized ones last. The file cannot be written to while one is open.
    let exe = dir().join("vanta.exe");
    for _ in 0..75 { if !exe.exists() || fs::OpenOptions::new().write(true).open(&exe).is_ok() { break; } thread::sleep(Duration::from_millis(200)); }
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    // A program that is running can be renamed but not overwritten.
    if to.exists() && fs::remove_file(to).is_err() {
        let old = to.with_extension("old");
        let _ = fs::remove_file(&old);
        fs::rename(to, &old).map_err(|e| format!("{} is in use: {e}", to.display()))?;
    }
    fs::copy(from, to).map(|_| ()).map_err(|e| format!("Could not copy {}: {e}", from.display()))
}

/// Copies the program `from` and the folder `tools` to their place and tells Windows about them.
pub fn put(from: &Path, tools: &Path) -> Result<(), String> {
    let to = dir();
    fs::create_dir_all(to.join("tools")).map_err(|e| e.to_string())?;
    for f in fs::read_dir(tools).map_err(|e| e.to_string())?.flatten().filter(|f| f.path().is_file()) {
        let t = to.join("tools").join(f.file_name());
        // FFmpeg is large and rarely changes.
        let same = |a: &Path, b: &Path| matches!((fs::metadata(a), fs::metadata(b)), (Ok(a), Ok(b)) if a.len() == b.len());
        if !same(&f.path(), &t) { copy(&f.path(), &t)?; }
    }
    let exe = to.join("vanta.exe");
    copy(from, &exe)?;
    if let Some(i) = icon() { let _ = fs::write(to.join("vanta.ico"), i); }
    shortcut("Programs")?;
    let kb = [exe.clone(), to.join("tools/ffmpeg.exe")].iter().filter_map(|p| fs::metadata(p).ok()).map(|m| m.len() / 1024).sum::<u64>().to_string();
    for (n, kind, v) in [("DisplayName", "REG_SZ", "Vanta".to_string()), ("DisplayVersion", "REG_SZ", env!("CARGO_PKG_VERSION").into()), ("Publisher", "REG_SZ", "Vanta".into()), ("DisplayIcon", "REG_SZ", to.join("vanta.ico").to_string_lossy().into()),
        ("InstallLocation", "REG_SZ", to.to_string_lossy().into()), ("UninstallString", "REG_SZ", format!("\"{}\" --uninstall", exe.display())), ("EstimatedSize", "REG_DWORD", kb), ("NoModify", "REG_DWORD", "1".into()), ("NoRepair", "REG_DWORD", "1".into())] {
        let ok = quiet("reg").args(["add", ENTRY, "/f", "/v", n, "/t", kind, "/d"]).arg(&v).stdout(Stdio::null()).status().is_ok_and(|s| s.success());
        if !ok { return Err("Windows did not accept the entry in its list of apps.".into()); }
    }
    // Starting with Windows must point to this copy from now on.
    if config::Config::load().autostart { core::set_autostart(true, &exe); }
    Ok(())
}

/// `silent` leaves the window closed: only the tray part starts again.
pub fn run(silent: bool) {
    quit_running();
    let done = std::env::current_exe().map_err(|e| e.to_string()).and_then(|me| {
        let ffmpeg = crate::frames::tool("ffmpeg.exe").ok_or("The tools folder is missing next to vanta.exe.")?;
        put(&me, ffmpeg.parent().unwrap())
    });
    match done {
        Ok(()) => { let _ = std::process::Command::new(dir().join("vanta.exe")).args(silent.then_some("--background")).current_dir(dir()).spawn(); }
        Err(e) => { message(&format!("Vanta could not be installed.\n\n{e}"), MB_ICONERROR); }
    }
}

pub fn remove() {
    if !here() { return; }
    if message("Remove Vanta from this PC?\n\nYour settings, reports and saved replays are kept.", MB_YESNO | MB_ICONQUESTION) != IDYES { return; }
    quit_running();
    let me = dir().join("vanta.exe");
    if helper::installed().is_some() {
        // Windows asks for permission, because the helper is in Program Files.
        let r = powershell(&format!("Start-Process -FilePath '{}' -ArgumentList '--remove-setup' -Verb RunAs -Wait", me.to_string_lossy().replace('\'', "''")));
        if r.is_err() && message("The admin helper was not removed. Remove the rest anyway?", MB_YESNO | MB_ICONWARNING) != IDYES { return; }
    }
    core::set_autostart(false, &me);
    for p in ["Programs", "Desktop"] { let _ = powershell(&format!("{}; if (Test-Path $l) {{ Remove-Item $l }}", link(p))); }
    let _ = quiet("reg").args(["delete", ENTRY, "/f"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    message("Vanta was removed.", MB_ICONINFORMATION);
    // A program cannot delete itself while it runs. Only our own files are named here.
    let d = dir().to_string_lossy().to_string();
    let _ = std::process::Command::new("cmd").raw_arg(format!("/d /c \"ping -n 3 127.0.0.1 >nul & rd /s /q \"{d}\\tools\" & del /q \"{d}\\vanta.exe\" \"{d}\\vanta.old\" \"{d}\\vanta.ico\" & rd \"{d}\"\"")).creation_flags(win::NO_WINDOW).current_dir(std::env::temp_dir()).spawn();
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_file_is_valid() {
        let f = super::icon().unwrap();
        assert_eq!(&f[..6], [0, 0, 1, 0, 1, 0]);
        assert_eq!(u32::from_le_bytes(f[14..18].try_into().unwrap()) as usize, f.len() - 22);
        assert_eq!(image::load_from_memory(&f[22..]).unwrap().width(), 256);
    }
}
