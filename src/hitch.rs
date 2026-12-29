//! Finds out what happened on the PC at the moment a game stuttered.
use crate::sensors::{Hw, NtQuerySystemInformation};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, ffi::c_void, time::Instant};

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Why { Heat, Power, Vram, Ram, /// Another program used the processor.
    Busy(String), /// Another program used the drive.
    Drive(String), Loading, Processor, Game }
impl Why {
    pub fn text(&self) -> String {
        match self {
            Self::Heat => "The graphics card was too hot".into(), Self::Power => "The graphics card ran out of power".into(), Self::Vram => "Video memory was full".into(), Self::Ram => "Memory was full".into(),
            Self::Busy(a) => format!("{} was using the processor", a.trim_end_matches(".exe")), Self::Drive(a) => format!("{} was using the drive", a.trim_end_matches(".exe")), Self::Loading => "The game was loading from the drive".into(), Self::Processor => "The processor was full".into(), Self::Game => "Nothing else was busy, so it came from the game".into(),
        }
    }
    pub fn tip(&self) -> &'static str {
        match self {
            Self::Heat => "Clean out dust or raise the fan speed.", Self::Power => "The power supply is at its limit.", Self::Vram => "Lower texture quality by one step.", Self::Ram => "Close more apps while you play.",
            Self::Busy(_) | Self::Drive(_) => "Add it to Apps to close, if you do not need it while playing.", Self::Loading => "Normal when entering a new area. A faster drive helps.", Self::Processor => "Lower view distance, crowds or physics.", Self::Game => "Often shaders being built. It gets better after a while.",
        }
    }
}
/// One stutter or drop. `t` is seconds into the session, `ms` the longest frame.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Drop { pub t: f32, pub ms: f32, pub fps: f32, pub why: Why }

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Proc { pub pid: u32, pub name: String, /// Processor time so far, in units of 100 ns.
    time: i64, /// Bytes read and written so far.
    bytes: i64 }

/// Every program with its processor time and drive use, in one question to Windows.
pub fn snapshot() -> Vec<Proc> {
    let (mut size, mut need) = (512 * 1024usize, 0u32);
    let mut b: Vec<u64> = vec![];
    for _ in 0..4 {
        b.resize(size / 8, 0);
        // 5 is SystemProcessInformation. A list that does not fit answers with the size it needs.
        if unsafe { NtQuerySystemInformation(5, b.as_mut_ptr() as *mut c_void, (b.len() * 8) as u32, &mut need) } == 0 { return read(&b); }
        size = need as usize + 64 * 1024;
    }
    vec![]
}
/// Offsets of SYSTEM_PROCESS_INFORMATION on 64-bit Windows.
fn read(b: &[u64]) -> Vec<Proc> {
    let whole = b.len() * 8;
    let base = b.as_ptr() as *const u8;
    let mut at = 0;
    let mut out = vec![];
    while at + 256 <= whole {
        unsafe {
            let long = |o: usize| (base.add(at + o) as *const i64).read_unaligned();
            let next = (base.add(at) as *const u32).read_unaligned() as usize;
            let len = (base.add(at + 56) as *const u16).read_unaligned() as usize / 2;
            let text = long(64) as *const u16;
            // The name lies in the same buffer.
            let inside = (text as usize) >= base as usize && text as usize + len * 2 <= base as usize + whole;
            let name = if len > 0 && inside { String::from_utf16_lossy(std::slice::from_raw_parts(text, len)) } else { String::new() };
            out.push(Proc { pid: long(80) as u32, name, time: long(40) + long(48), bytes: long(232) + long(240) });
            if next == 0 { break; }
            at += next;
        }
    }
    out
}

/// What the other programs and the game did since the last look.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Load { /// Busiest other program, in processor cores.
    cpu: (String, f32), /// Other program using the drive most, in MB a second.
    drive: (String, f32), /// The game itself, in MB a second.
    game: f32 }

#[derive(Default)]
pub struct Watch { old: HashMap<u32, Proc>, at: Option<Instant>, avg: f32, count: u32, worst: f32, usual: f32, last: f32 }

/// Never blamed: idle time, the kernel, and what draws the desktop.
const QUIET: &[&str] = &["", "system", "idle", "memory compression", "registry", "dwm.exe", "csrss.exe"];
const MB: f32 = 1_048_576.0;

impl Watch {
    /// Every frame of the game while it is in front.
    pub fn frame(&mut self, ms: f32) {
        // Longer gaps are loading screens.
        if ms.is_nan() || !(0.05..250.0).contains(&ms) { return; }
        self.count += 1;
        if self.count > 120 && ms > 25.0 && ms > self.avg * 2.5 { self.worst = self.worst.max(ms); }
        self.avg = if self.avg == 0.0 { ms } else { self.avg * 0.97 + ms * 0.03 };
    }
    fn load(&mut self, now: Vec<Proc>, game: &str, secs: f32) -> Load {
        let mut l = Load::default();
        let mut sums: HashMap<&str, (f32, f32)> = HashMap::new();
        for p in &now {
            let Some(o) = self.old.get(&p.pid).filter(|o| o.name == p.name) else { continue };
            let e = sums.entry(&p.name).or_default();
            e.0 += (p.time - o.time).max(0) as f32 / 1e7 / secs;
            e.1 += (p.bytes - o.bytes).max(0) as f32 / MB / secs;
        }
        for (n, (cpu, drive)) in sums {
            if n.eq_ignore_ascii_case(game) { l.game = drive; continue; }
            if QUIET.contains(&n.to_lowercase().as_str()) { continue; }
            if cpu > l.cpu.1 { l.cpu = (n.into(), cpu); }
            if drive > l.drive.1 { l.drive = (n.into(), drive); }
        }
        self.old = now.into_iter().map(|p| (p.pid, p)).collect();
        l
    }
    /// Once a second. `t` is the time in the session, `front` whether the game was in front.
    pub fn tick(&mut self, game: &str, hw: &Hw, fps: f32, t: f32, front: bool) -> Option<Drop> {
        let now = snapshot();
        let secs = self.at.replace(Instant::now()).map_or(0.0, |a| a.elapsed().as_secs_f32());
        let l = self.load(now, game, secs.max(0.2));
        self.judge(&l, hw, fps, t, front && secs > 0.0 && secs < 5.0)
    }
    fn judge(&mut self, l: &Load, hw: &Hw, fps: f32, t: f32, front: bool) -> Option<Drop> {
        let worst = std::mem::take(&mut self.worst);
        if !front || fps <= 0.0 { return None; }
        let fell = self.usual > 0.0 && fps < self.usual * 0.65;
        // The usual speed follows slowly, so a menu or a new area becomes normal after a while.
        self.usual = if self.usual == 0.0 { fps } else { self.usual * 0.95 + fps * 0.05 };
        if worst == 0.0 && !fell || self.count <= 120 { return None; }
        // One bad moment is told once.
        if self.last > 0.0 && t - self.last < 4.0 { self.last = t; return None; }
        self.last = t;
        Some(Drop { t, ms: if worst > 0.0 { worst } else { 1000.0 / fps }, fps, why: why(l, hw) })
    }
}

/// The most certain cause first. What is only likely comes later.
fn why(l: &Load, hw: &Hw) -> Why {
    if let Some(s) = &hw.gpu_throttle { return if s.contains("power") { Why::Power } else { Why::Heat }; }
    if hw.vram_used.zip(hw.vram_total).is_some_and(|(u, t)| u / t.max(0.1) > 0.96) { return Why::Vram; }
    if hw.ram_total > 0.0 && hw.ram_used / hw.ram_total > 0.95 { return Why::Ram; }
    if l.cpu.1 >= 1.5 || l.cpu.1 >= 0.7 && hw.cpu_max_core >= 90.0 { return Why::Busy(l.cpu.0.clone()); }
    if l.drive.1 >= 80.0 { return Why::Drive(l.drive.0.clone()); }
    if l.game >= 60.0 { return Why::Loading; }
    if hw.cpu >= 90.0 || hw.cpu_max_core >= 97.0 { return Why::Processor; }
    Why::Game
}

/// Causes with how often they came up, most frequent first.
pub fn summary(d: &[Drop]) -> Vec<(Why, usize)> {
    let mut v: Vec<(Why, usize)> = vec![];
    for x in d { match v.iter_mut().find(|y| y.0 == x.why) { Some(y) => y.1 += 1, None => v.push((x.why.clone(), 1)) } }
    v.sort_by_key(|x| std::cmp::Reverse(x.1));
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_lists_this_program() {
        let a = snapshot();
        let mut x = 0u64;
        for i in 0..60_000_000u64 { x = std::hint::black_box(x.wrapping_add(i * i)); }
        let f = std::env::temp_dir().join(format!("vanta-hitch-{}", std::process::id()));
        std::fs::write(&f, vec![1u8; 8 << 20]).unwrap();
        let b = snapshot();
        std::fs::remove_file(f).unwrap();
        let me = |v: &[Proc]| v.iter().find(|p| p.pid == std::process::id()).cloned().unwrap();
        let exe = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned();
        assert!(a.len() > 20 && me(&a).name.eq_ignore_ascii_case(&exe), "{:?}", me(&a));
        assert!(me(&b).time > me(&a).time && me(&b).bytes - me(&a).bytes >= 8 << 20, "{:?} {:?}", me(&a), me(&b));
    }
    #[test]
    fn a_stutter_gets_its_cause() {
        let mut w = Watch::default();
        let hw = Hw { cpu: 40.0, cpu_max_core: 60.0, ram_used: 8.0, ram_total: 16.0, vram_used: Some(6.0), vram_total: Some(12.0), ..Default::default() };
        let calm = Load::default();
        for s in 0..5 { for _ in 0..60 { w.frame(16.6); } assert_eq!(w.judge(&calm, &hw, 60.0, s as f32, true), None); }
        w.frame(90.0);
        let d = w.judge(&Load { cpu: ("Scan.exe".into(), 2.0), ..Default::default() }, &hw, 58.0, 6.0, true).unwrap();
        assert_eq!((d.ms, d.why), (90.0, Why::Busy("Scan.exe".into())));
        // The same moment is not told twice, and nothing counts behind another window.
        w.frame(90.0);
        assert_eq!(w.judge(&calm, &hw, 58.0, 7.0, true), None);
        w.frame(90.0);
        assert_eq!(w.judge(&calm, &hw, 58.0, 30.0, false), None);
        // Loading screens are not stutters. Half the speed is, even with even frames.
        w.frame(900.0);
        assert_eq!(w.judge(&calm, &hw, 58.0, 40.0, true), None);
        assert_eq!(w.judge(&Load { game: 200.0, ..Default::default() }, &hw, 30.0, 50.0, true).unwrap().why, Why::Loading);
        assert_eq!(why(&calm, &Hw { vram_used: Some(11.9), ..hw.clone() }), Why::Vram);
        assert_eq!(why(&calm, &hw), Why::Game);
        let one = |y: Why| Drop { t: 0.0, ms: 1.0, fps: 1.0, why: y };
        assert_eq!(summary(&[one(Why::Game), one(Why::Vram), one(Why::Vram)]), [(Why::Vram, 2), (Why::Game, 1)]);
    }
    #[test]
    fn work_is_added_up_per_program() {
        let p = |pid, name: &str, time, bytes| Proc { pid, name: name.into(), time, bytes };
        let mut w = Watch::default();
        w.load(vec![p(1, "a.exe", 0, 0), p(2, "a.exe", 0, 0), p(3, "Game.exe", 0, 0), p(4, "dwm.exe", 0, 0)], "game.exe", 1.0);
        let l = w.load(vec![p(1, "a.exe", 5_000_000, 0), p(2, "a.exe", 5_000_000, 100 << 20), p(3, "Game.exe", 90_000_000, 70 << 20), p(4, "dwm.exe", 90_000_000, 0), p(5, "new.exe", 90_000_000, 0)], "game.exe", 1.0);
        assert_eq!(l, Load { cpu: ("a.exe".into(), 1.0), drive: ("a.exe".into(), 100.0), game: 70.0 });
    }
}
