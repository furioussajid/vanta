//! Frame timing from our helper, or from RTSS (the engine behind Afterburner).
use crate::{helper::Link, win::Shared};
use std::collections::VecDeque;

const STEP: f32 = 0.1;
/// Frame-time histogram: exact enough for 1% lows, tiny for any session length.
#[derive(Clone)]
pub struct FrameStats { hist: Vec<u32>, pub count: u64, pub total_ms: f64, pub stutters: u32, avg: f32 }
impl Default for FrameStats { fn default() -> Self { Self { hist: vec![0; 10_000], count: 0, total_ms: 0.0, stutters: 0, avg: 0.0 } } }
/// Longer gaps than this are loading, not slow frames.
const PAUSE: f32 = 250.0;
impl FrameStats {
    pub fn add(&mut self, ms: f32) {
        if ms.is_nan() || ms < 0.05 { return; }
        // Loading screens stop drawing for a moment. Counting that as gameplay ruins the 1% low.
        if ms >= PAUSE { return; }
        self.hist[((ms / STEP) as usize).min(9_999)] += 1;
        self.count += 1;
        self.total_ms += ms as f64;
        // A stutter is a frame that is both long and far slower than its neighbours.
        if self.count > 30 && ms > 25.0 && ms > self.avg * 2.5 { self.stutters += 1; }
        self.avg = if self.avg == 0.0 { ms } else { self.avg * 0.97 + ms * 0.03 };
    }
    pub fn fps(&self) -> f32 { if self.total_ms > 0.0 { (self.count as f64 * 1000.0 / self.total_ms) as f32 } else { 0.0 } }
    /// FPS of the slowest `share` of frames, averaged. 0.01 is the "1% low".
    pub fn low(&self, share: f64) -> f32 {
        let want = ((self.count as f64 * share).ceil() as u64).max(1);
        let (mut n, mut ms) = (0u64, 0.0);
        for (i, &c) in self.hist.iter().enumerate().rev() {
            let take = (c as u64).min(want - n);
            ms += take as f64 * (i as f64 + 0.5) * STEP as f64;
            n += take;
            if n == want { break; }
        }
        if n == 0 || ms == 0.0 { 0.0 } else { (n as f64 * 1000.0 / ms) as f32 }
    }
    pub fn percentile(&self, p: f64) -> f32 {
        let want = (self.count as f64 * p).ceil() as u64;
        let mut n = 0;
        for (i, &c) in self.hist.iter().enumerate() { n += c as u64; if n >= want && n > 0 { return (i as f32 + 0.5) * STEP; } }
        0.0
    }
}

#[derive(Default)]
pub struct Batch { pub frames: Vec<f32>, pub latency: Vec<f32> }

#[derive(Default)]
pub struct FrameSource { pid: u32, rtss_pos: Option<(u32, u32)>, pub source: &'static str }

pub const RTSS: &str = "RTSSSharedMemoryV2";
pub fn rtss_open(write: bool) -> Option<Shared> {
    let m = Shared::open(RTSS, write)?;
    (m.u32(0) == u32::from_be_bytes(*b"RTSS") && m.u32(4) >= 0x20005).then_some(m)
}

impl FrameSource {
    pub fn stop(&mut self) { *self = Self::default(); }

    /// New frame times since the last call for this process.
    pub fn poll(&mut self, link: &Link, pid: u32) -> Batch {
        if let Some((_, ms)) = crate::win::rehearsal() { return Batch { frames: if ms > 0.0 { vec![ms; (250.0 / ms) as usize] } else { vec![] }, latency: vec![] }; }
        if self.pid != pid { self.pid = pid; self.rtss_pos = None; }
        link.watch(pid);
        let (own, rtss) = (link.frames(pid), self.poll_rtss(pid));
        // Never mix the two: each counts every frame.
        if !own.frames.is_empty() { self.source = "Vanta"; return own; }
        if self.source == "Vanta" && link.alive() { return own; }
        if !rtss.frames.is_empty() { self.source = "RTSS"; }
        rtss
    }

    fn poll_rtss(&mut self, pid: u32) -> Batch {
        let mut out = Batch::default();
        let Some(m) = rtss_open(false) else { return out };
        let (size, off, n) = (m.u32(8) as usize, m.u32(12) as usize, m.u32(16).min(1024) as usize);
        for e in (0..n).map(|i| off + i * size).filter(|&e| m.u32(e) == pid) {
            // Offsets follow RTSS_SHARED_MEMORY_APP_ENTRY in RTSSSharedMemory.h.
            let (t0, t1, frames, pos) = (m.u32(e + 268), m.u32(e + 272), m.u32(e + 276), m.u32(e + 5020));
            if let Some((last, last_t0)) = self.rtss_pos {
                let new = pos.wrapping_sub(last) & 1023;
                if new > 0 {
                    out.frames.extend((0..new).map(|i| m.u32(e + 924 + (((last + i) & 1023) as usize) * 4) as f32 / 1000.0));
                } else if t0 != last_t0 && t1 > t0 && frames > 0 {
                    // Per-frame history is off in RTSS: use its once-a-second average.
                    out.frames.extend(std::iter::repeat_n((t1 - t0) as f32 / frames as f32, frames as usize));
                }
            }
            self.rtss_pos = Some((pos, t0));
            break;
        }
        out
    }
}

pub fn tool(name: &str) -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // Next to the program first, then the project folder while developing.
    exe.ancestors().skip(1).take(4).map(|d| d.join("tools").join(name)).find(|p| p.is_file())
}

/// Finds the PresentMon columns we need by name.
pub struct Columns { frame: usize, latency: Vec<usize> }
impl Columns {
    pub fn parse(header: &str) -> Option<Self> {
        let h: Vec<&str> = header.trim().split(',').collect();
        let find = |names: &[&str]| names.iter().filter_map(|n| h.iter().position(|c| c.eq_ignore_ascii_case(n))).collect::<Vec<_>>();
        Some(Self {
            frame: *find(&["MsBetweenPresents", "FrameTime", "MsBetweenAppStart"]).first()?,
            // Best measurement first: click to screen, then frame start to screen.
            latency: find(&["MsClickToPhotonLatency", "ClickToPhotonLatency", "MsAllInputToPhotonLatency", "MsPCLatency", "DisplayLatency", "MsUntilDisplayed"]),
        })
    }
    pub fn row(&self, line: &str) -> (Option<f32>, Option<f32>) {
        let c: Vec<&str> = line.trim().split(',').collect();
        let num = |i: usize| c.get(i).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite() && *v > 0.0);
        (num(self.frame), self.latency.iter().find_map(|&i| num(i)))
    }
}

#[derive(Default)]
pub struct Recent { pub ms: VecDeque<f32> }
impl Recent {
    pub fn push(&mut self, f: &[f32]) { self.ms.extend(f); while self.ms.len() > 2000 { self.ms.pop_front(); } }
    /// FPS over roughly the last second.
    pub fn fps(&self) -> f32 {
        let (mut t, mut n) = (0.0, 0);
        for v in self.ms.iter().rev() { t += v; n += 1; if t >= 1000.0 { break; } }
        if t > 0.0 { n as f32 * 1000.0 / t } else { 0.0 }
    }
    pub fn stats(&self) -> FrameStats { let mut s = FrameStats::default(); self.ms.iter().for_each(|&v| s.add(v)); s }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_percent_low_averages_slowest_frames() {
        let mut s = FrameStats::default();
        for i in 0..1000 { s.add(if i % 100 == 99 { 50.0 } else { 10.0 }); }
        assert!((s.fps() - 96.15).abs() < 0.2, "{}", s.fps());
        assert!((s.low(0.01) - 20.0).abs() < 0.1, "{}", s.low(0.01));
        assert_eq!(s.stutters, 10);
        assert!((s.percentile(0.5) - 10.05).abs() < 0.11);
    }
    #[test]
    fn loading_pauses_do_not_count() {
        let mut s = FrameStats::default();
        for i in 0..1000 { s.add(if i % 100 == 0 { 900.0 } else { 16.0 }); }
        assert!((s.low(0.01) - 62.5).abs() < 1.0 && s.count == 990, "{}", s.low(0.01));
    }
    #[test]
    fn reads_presentmon_rows() {
        let c = Columns::parse("Application,ProcessID,MsBetweenPresents,DisplayLatency,MsClickToPhotonLatency").unwrap();
        assert_eq!(c.row("g.exe,1,16.6,22.5,NA"), (Some(16.6), Some(22.5)));
        assert_eq!(c.row("g.exe,1,16.6,22.5,31.0"), (Some(16.6), Some(31.0)));
    }
    #[test]
    fn empty_stats_are_zero() { let s = FrameStats::default(); assert_eq!((s.fps(), s.low(0.01), s.percentile(0.99)), (0.0, 0.0, 0.0)); }
}
