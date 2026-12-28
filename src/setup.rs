//! The installer is Vanta itself with its files attached to the end:
//! program, packed files, length of the program (8 bytes), `MARK`.
//! The packed part is one deflate stream of name length, name, size and bytes for each file.
use crate::{config::Config, core, install};
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use std::{fs::{self, File}, io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write}, os::windows::process::CommandExt, path::{Path, PathBuf}};

const MARK: &[u8; 16] = b"VANTA-SETUP-0001";

/// The file of this program, the length of the program alone, and the length of the packed part.
fn open(p: &Path) -> Option<(File, u64, u64)> {
    let mut f = File::open(p).ok()?;
    let len = f.seek(SeekFrom::End(-24)).ok()?;
    let mut end = [0u8; 24];
    f.read_exact(&mut end).ok()?;
    let own = u64::from_le_bytes(end[..8].try_into().unwrap());
    (&end[8..] == MARK && own < len).then_some((f, own, len - own))
}
pub fn attached() -> bool { std::env::current_exe().is_ok_and(|e| open(&e).is_some()) }

fn attach(program: &Path, tools: &Path, out: &Path) -> io::Result<()> {
    let own = fs::metadata(program)?.len();
    let mut w = BufWriter::new(File::create(out)?);
    io::copy(&mut File::open(program)?, &mut w)?;
    let mut z = DeflateEncoder::new(&mut w, Compression::best());
    for f in fs::read_dir(tools)?.flatten().filter(|f| f.path().is_file()) {
        let name = f.file_name().to_string_lossy().into_owned();
        z.write_all(&[name.len() as u8])?;
        z.write_all(name.as_bytes())?;
        z.write_all(&f.metadata()?.len().to_le_bytes())?;
        io::copy(&mut File::open(f.path())?, &mut z)?;
    }
    z.write_all(&[0])?;
    z.finish()?;
    w.write_all(&own.to_le_bytes())?;
    w.write_all(MARK)?;
    w.flush()
}

pub fn pack(out: &str) -> Result<(), String> {
    let tools = crate::frames::tool("ffmpeg.exe").ok_or("The tools folder is missing.")?;
    attach(&std::env::current_exe().map_err(|e| e.to_string())?, tools.parent().unwrap(), Path::new(out)).map_err(|e| e.to_string())
}

/// Writes `vanta.exe` and `tools` to `to`. `step` hears how much is done, from 0 to 1.
fn unpack(from: &Path, to: &Path, step: &dyn Fn(f32)) -> io::Result<()> {
    let bad = || io::Error::other("The installer is damaged. Download it again.");
    let (mut f, own, packed) = open(from).ok_or_else(bad)?;
    fs::create_dir_all(to.join("tools"))?;
    f.seek(SeekFrom::Start(0))?;
    if io::copy(&mut (&mut f).take(own), &mut File::create(to.join("vanta.exe"))?)? != own { return Err(bad()); }
    let mut z = DeflateDecoder::new(BufReader::new(f.take(packed)));
    let mut buf = vec![0u8; 1 << 18];
    loop {
        let mut n = [0u8];
        z.read_exact(&mut n)?;
        if n[0] == 0 { return Ok(()); }
        let (mut name, mut size) = (vec![0u8; n[0] as usize], [0u8; 8]);
        z.read_exact(&mut name)?;
        z.read_exact(&mut size)?;
        let name = String::from_utf8(name).map_err(|_| bad())?;
        if name.contains(['/', '\\', ':']) || name.starts_with('.') { return Err(bad()); }
        let (mut out, mut left) = (File::create(to.join("tools").join(name))?, u64::from_le_bytes(size));
        while left > 0 {
            let k = left.min(buf.len() as u64) as usize;
            z.read_exact(&mut buf[..k])?;
            out.write_all(&buf[..k])?;
            left -= k as u64;
            step(z.total_in() as f32 / packed as f32);
        }
    }
}

/// Removes the unpacked files again, also when something goes wrong.
struct Temp(PathBuf);
impl Drop for Temp { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

/// Installs or updates, then starts the tray part. `step` gets progress from 0 to 1 and what is happening.
pub fn install(start_with_windows: bool, desktop: bool, step: &dyn Fn(f32, &str)) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let t = Temp(std::env::temp_dir().join(format!("vanta-setup-{}", std::process::id())));
    unpack(&me, &t.0, &|k| step(k * 0.7, "Unpacking")).map_err(|e| e.to_string())?;
    step(0.72, "Closing the running Vanta");
    install::quit_running();
    step(0.8, "Copying");
    let exe = install::dir().join("vanta.exe");
    let mut c = Config::load();
    if c.autostart != start_with_windows {
        c.autostart = start_with_windows;
        c.save().map_err(|e| e.to_string())?;
        core::set_autostart(start_with_windows, &exe);
    }
    install::put(&t.0.join("vanta.exe"), &t.0.join("tools"))?;
    if desktop { install::desktop_shortcut()?; }
    step(0.97, "Starting");
    open_vanta(Some("--background"))
}

pub fn open_vanta(arg: Option<&str>) -> Result<(), String> {
    let d = install::dir();
    // Settings meant for testing the installer must not reach the app.
    std::process::Command::new(d.join("vanta.exe")).args(arg).env_remove("VANTA_SNAP").creation_flags(crate::win::NO_WINDOW).current_dir(&d).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// `VantaSetup.exe --quiet`: no window, and everything stays as it was chosen before.
/// `show`: the update was started from the window, so the window comes back.
pub fn quietly(show: bool) -> Result<(), String> {
    install(Config::load().autostart, false, &|_, _| {})?;
    if show { std::thread::sleep(std::time::Duration::from_secs(2)); open_vanta(Some("--ui"))?; }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packs_and_unpacks() {
        let t = Temp(std::env::temp_dir().join(format!("vanta-pack-test-{}", std::process::id())));
        let (tools, out) = (t.0.join("in"), t.0.join("out"));
        fs::create_dir_all(&tools).unwrap();
        let big: Vec<u8> = (0..700_000u32).flat_map(|i| i.wrapping_mul(2_654_435_761).to_le_bytes()).collect();
        fs::write(t.0.join("p.exe"), b"program").unwrap();
        fs::write(tools.join("big.bin"), &big).unwrap();
        fs::write(tools.join("empty.txt"), b"").unwrap();
        let s = t.0.join("s.exe");
        attach(&t.0.join("p.exe"), &tools, &s).unwrap();
        assert!(open(&t.0.join("p.exe")).is_none());
        unpack(&s, &out, &|k| assert!((0.0..=1.0).contains(&k))).unwrap();
        assert_eq!(fs::read(out.join("vanta.exe")).unwrap(), b"program");
        assert_eq!(fs::read(out.join("tools/big.bin")).unwrap(), big);
        assert_eq!(fs::read(out.join("tools/empty.txt")).unwrap(), b"");
        // Cut short while downloading.
        let b = fs::read(&s).unwrap();
        fs::write(&s, &b[..b.len() / 2]).unwrap();
        assert!(unpack(&s, &out, &|_| {}).is_err());
    }
}
