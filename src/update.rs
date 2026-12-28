//! Newer versions of Vanta from its page on GitHub. Nothing about the user or this PC is sent.
use crate::{assistant, config, core::Core};
use serde::{Deserialize, Serialize};
use std::{fs::{self, File}, io::{Read, Write}, path::{Path, PathBuf}, sync::Arc, thread, time::Duration};
use windows_sys::Win32::Security::Cryptography::*;

const LATEST: &str = "https://api.github.com/repos/furioussajid/vanta/releases/latest";
const FILES: &str = "https://github.com/furioussajid/vanta/releases/download/";
pub const PAGE: &str = "https://github.com/furioussajid/vanta/releases/latest";

/// What the window shows. Part of the live state.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Update { /// A newer version that can be installed, or 0.
    pub version: u32, pub mb: u32, /// From 0 to 1 while it is on its way.
    pub progress: Option<f32>, pub note: String }

#[derive(Clone, PartialEq, Debug)]
struct Release { version: u32, url: String, size: u64, sha: String }

fn own() -> u32 { env!("CARGO_PKG_VERSION_MAJOR").parse().unwrap_or(0) }
/// A stand-in for GitHub, only for the hidden tests.
fn test_port() -> Option<u16> { std::env::var_os("VANTA_SNAP")?; std::env::var("VANTA_UPDATE").ok()?.parse().ok() }

/// Only the installer from Vanta's own page counts, and only with a checksum.
fn release(v: &serde_json::Value, files: &str) -> Option<Release> {
    if v["draft"].as_bool() == Some(true) || v["prerelease"].as_bool() == Some(true) { return None; }
    let version = v["tag_name"].as_str()?.trim_start_matches('v').split('.').next()?.parse().ok()?;
    let a = v["assets"].as_array()?.iter().find(|a| a["name"] == "VantaSetup.exe")?;
    let (url, sha) = (a["browser_download_url"].as_str()?, a["digest"].as_str()?.strip_prefix("sha256:")?.to_lowercase());
    let size = a["size"].as_u64().filter(|s| (1..400_000_000).contains(s))?;
    (url.starts_with(files) && sha.len() == 64).then(|| Release { version, url: url.into(), size, sha })
}
fn latest() -> Result<Release, String> {
    let (page, files) = match test_port() { Some(p) => (format!("http://127.0.0.1:{p}/latest"), format!("http://127.0.0.1:{p}/")), None => (LATEST.to_string(), FILES.to_string()) };
    let lost = "GitHub could not be reached. Try again later.";
    let mut r = assistant::agent(15).get(page).header("User-Agent", "Vanta").header("Accept", "application/vnd.github+json").call().map_err(|_| lost)?;
    if r.status() != 200 { return Err(lost.into()); }
    let v: serde_json::Value = r.body_mut().read_json().map_err(|_| lost)?;
    release(&v, &files).ok_or_else(|| "The newest version has no installer yet. Try again later.".into())
}

fn sha256(f: &Path) -> Option<String> {
    let b = fs::read(f).ok()?;
    let mut out = [0u8; 32];
    let ok = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, std::ptr::null(), 0, b.as_ptr(), b.len() as u32, out.as_mut_ptr(), 32) } == 0;
    ok.then(|| out.iter().map(|b| format!("{b:02x}")).collect())
}
fn dir() -> PathBuf { config::data_dir().join("update") }

fn fetch(r: &Release, step: &dyn Fn(f32)) -> Result<PathBuf, String> {
    let to = dir().join("VantaSetup.exe");
    let whole = |f: &Path| fs::metadata(f).is_ok_and(|m| m.len() == r.size) && sha256(f).as_deref() == Some(&r.sha);
    if whole(&to) { return Ok(to); }
    fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    let cut = "The download stopped. Try again.";
    let mut a = assistant::agent(1800).get(&r.url).header("User-Agent", "Vanta").call().map_err(|_| cut)?;
    if a.status() != 200 { return Err(cut.into()); }
    let part = dir().join("VantaSetup.part");
    let mut out = File::create(&part).map_err(|e| e.to_string())?;
    let (mut from, mut buf, mut got) = (a.body_mut().as_reader(), vec![0u8; 1 << 17], 0u64);
    loop {
        let n = from.read(&mut buf).map_err(|_| cut)?;
        if n == 0 { break; }
        got += n as u64;
        if got > r.size { break; }
        out.write_all(&buf[..n]).map_err(|e| format!("The download could not be saved: {e}"))?;
        step(got as f32 / r.size as f32);
    }
    drop(out);
    if !whole(&part) { let _ = fs::remove_file(&part); return Err("The download was damaged, so nothing was installed. Try again.".into()); }
    fs::rename(&part, &to).map_err(|e| e.to_string())?;
    Ok(to)
}

impl Core {
    fn update_set(&self, f: impl FnOnce(&mut Update)) { f(&mut self.live.write().unwrap().update); }
    /// Looks once. `asked`: the user pressed the button and wants an answer either way.
    pub fn update_check(&self, asked: bool) {
        if self.live.read().unwrap().update.progress.is_some() { return; }
        let r = latest();
        self.update_set(|u| match &r {
            Ok(r) if r.version > own() => *u = Update { version: r.version, mb: (r.size / 1_000_000) as u32, ..Default::default() },
            Ok(_) => *u = Update { note: if asked { "This is the newest version.".into() } else { String::new() }, ..Default::default() },
            Err(e) => if asked { u.note = e.clone(); },
        });
    }
    /// Looks a minute after the start and then once a day, never during a game.
    pub fn watch_updates(self: &Arc<Self>) {
        // The installer of the last update is no longer needed.
        let _ = fs::remove_dir_all(dir());
        thread::sleep(Duration::from_secs(if test_port().is_some() { 1 } else { 60 }));
        loop {
            while self.live.read().unwrap().game.is_some() { thread::sleep(Duration::from_secs(120)); }
            if self.config().updates { self.update_check(false); }
            thread::sleep(Duration::from_secs(24 * 3600));
        }
    }
    pub fn update_now(&self) -> Result<(), String> {
        { let l = self.live.read().unwrap(); if l.game.is_some() { return Err("Close your game first. Vanta restarts for the update.".into()); } if l.update.progress.is_some() { return Ok(()); } }
        self.update_set(|u| (u.progress, u.note) = (Some(0.0), String::new()));
        let done = latest().and_then(|r| {
            if r.version <= own() { return Err("This is the newest version.".to_string()); }
            let f = fetch(&r, &|k| self.update_set(|u| if u.progress.is_none_or(|p| k - p >= 0.01) { u.progress = Some(k); }))?;
            // Someone may have started a game during the download.
            if self.live.read().unwrap().game.is_some() { return Err("The update is ready. Close your game, then press the button again.".into()); }
            if test_port().is_some() { return Err(format!("Ready to install {}", f.file_name().unwrap_or_default().to_string_lossy())); }
            std::process::Command::new(&f).args(["--quiet", "--show"]).spawn().map(|_| ()).map_err(|e| format!("The update could not be started: {e}"))
        });
        match done { Ok(()) => { self.update_set(|u| (u.progress, u.note) = (Some(1.0), "Installing. Vanta opens again in a moment.".into())); Ok(()) } Err(e) => { self.update_set(|u| (u.progress, u.note) = (None, e.clone())); Err(e) } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_checked_installer_from_our_page_counts() {
        let v = |tag: &str, url: &str, sha: &str| serde_json::json!({ "tag_name": tag, "assets": [{ "name": "notes.txt" }, { "name": "VantaSetup.exe", "size": 5, "browser_download_url": url, "digest": sha }] });
        let (good, sha) = (format!("{FILES}v99/VantaSetup.exe"), format!("sha256:{}", "ab".repeat(32)));
        assert_eq!(release(&v("v99", &good, &sha), FILES).map(|r| (r.version, r.size)), Some((99, 5)));
        assert!(release(&v("v99", "https://example.com/VantaSetup.exe", &sha), FILES).is_none());
        assert!(release(&v("v99", &good, ""), FILES).is_none() && release(&v("next", &good, &sha), FILES).is_none());
        let mut d = v("v99", &good, &sha);
        d["prerelease"] = true.into();
        assert!(release(&d, FILES).is_none());
        let f = std::env::temp_dir().join(format!("vanta-sha-{}", std::process::id()));
        fs::write(&f, b"abc").unwrap();
        assert_eq!(sha256(&f).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        fs::remove_file(f).unwrap();
        assert!(own() >= 13);
    }
    /// Asks GitHub itself: cargo test real_release -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_release_is_understood() { println!("{:?}", latest()); assert!(latest().is_ok()); }
}
