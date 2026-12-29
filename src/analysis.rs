//! Turns samples into a bottleneck verdict, advice and a saved report.
use crate::{config, frames::FrameStats, sensors::Hw};
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Sample { pub t: f32, pub fps: f32, pub cpu: f32, pub gpu: Option<f32>, pub cpu_temp: Option<f32>, pub gpu_temp: Option<f32> }

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Report {
    pub id: String,
    pub benchmark: bool,
    pub game: String,
    pub when: String,
    pub secs: f32,
    pub fps: f32,
    pub low1: f32,
    pub low01: f32,
    pub frame_ms: f32,
    pub p99_ms: f32,
    pub stutters: u32,
    pub latency: Option<f32>,
    pub cpu: f32,
    /// Average load of the busiest core.
    #[serde(default)]
    pub core: f32,
    pub gpu: Option<f32>,
    pub cpu_temp_max: Option<f32>,
    pub gpu_temp_max: Option<f32>,
    pub ram_max: f32,
    pub ram_total: f32,
    pub vram_max: Option<f32>,
    pub vram_total: Option<f32>,
    pub ping: Option<f32>,
    pub bottleneck: String,
    pub advice: Vec<String>,
    pub series: Vec<Sample>,
    /// Stutters and drops with what happened at that moment.
    #[serde(default)]
    pub drops: Vec<crate::hitch::Drop>,
}

#[derive(Default, Clone, Copy)]
struct Avg { sum: f64, n: u32 }
impl Avg {
    fn add(&mut self, v: f32) { self.sum += v as f64; self.n += 1; }
    fn get(&self) -> Option<f32> { (self.n > 0).then(|| (self.sum / self.n as f64) as f32) }
}
fn max(a: &mut Option<f32>, b: Option<f32>) { if let Some(b) = b { *a = Some(a.map_or(b, |a| a.max(b))); } }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Limit { Gpu, Cpu, Vram, Ram, Heat, Capped, Unknown }
impl Limit {
    pub fn label(self) -> &'static str {
        match self { Self::Gpu => "GPU", Self::Cpu => "CPU", Self::Vram => "Video memory", Self::Ram => "System memory", Self::Heat => "Heat", Self::Capped => "FPS cap", Self::Unknown => "Not enough data" }
    }
}

/// Decides what holds FPS back from averages. Order matters: a full memory pool
/// or heat causes high GPU or CPU load, so those are checked first.
pub fn limit(cpu: f32, core: f32, gpu: Option<f32>, ram: f32, vram: Option<f32>, throttled: bool) -> Limit {
    if throttled { return Limit::Heat; }
    if vram.is_some_and(|v| v > 0.96) { return Limit::Vram; }
    if ram > 0.95 { return Limit::Ram; }
    match gpu {
        Some(g) if g >= 92.0 => Limit::Gpu,
        Some(_) if cpu >= 85.0 || core >= 92.0 => Limit::Cpu,
        Some(_) => Limit::Capped,
        None => Limit::Unknown,
    }
}
pub fn live_limit(hw: &Hw) -> Limit {
    limit(hw.cpu, hw.cpu_max_core, hw.gpu, hw.ram_used / hw.ram_total.max(0.1), hw.vram_used.zip(hw.vram_total).map(|(u, t)| u / t.max(0.1)), hw.gpu_throttle.is_some())
}

pub struct Session {
    pub game: String, pub benchmark: bool, pub frames: FrameStats, pub t: f32, when: String,
    cpu: Avg, core: Avg, gpu: Avg, ping: Avg, latency: Avg, throttled: u32, ticks: u32, report: Report, every: u32,
}
impl Session {
    pub fn new(game: &str, benchmark: bool) -> Self {
        Self { game: game.into(), benchmark, frames: Default::default(), t: 0.0, when: now_text(), cpu: Avg::default(), core: Avg::default(), gpu: Avg::default(),
            ping: Avg::default(), latency: Avg::default(), throttled: 0, ticks: 0, report: Report::default(), every: 1 }
    }
    pub fn latency(&mut self, v: &[f32]) { v.iter().for_each(|&x| self.latency.add(x)); }
    /// Call about once a second.
    pub fn sample(&mut self, hw: &Hw, fps: f32, ping: Option<f32>, dt: f32) {
        self.t += dt;
        self.ticks += 1;
        self.cpu.add(hw.cpu);
        self.core.add(hw.cpu_max_core);
        if let Some(g) = hw.gpu { self.gpu.add(g); }
        if let Some(p) = ping { self.ping.add(p); }
        self.throttled += hw.gpu_throttle.is_some() as u32;
        let r = &mut self.report;
        max(&mut r.cpu_temp_max, hw.cpu_temp);
        max(&mut r.gpu_temp_max, hw.gpu_temp);
        max(&mut r.vram_max, hw.vram_used);
        r.vram_total = hw.vram_total;
        r.ram_max = r.ram_max.max(hw.ram_used);
        r.ram_total = hw.ram_total;
        if self.ticks % self.every == 0 {
            r.series.push(Sample { t: self.t, fps, cpu: hw.cpu, gpu: hw.gpu, cpu_temp: hw.cpu_temp, gpu_temp: hw.gpu_temp });
            // Long sessions: halve the detail instead of growing without limit.
            if r.series.len() >= 600 { let mut i = 0; r.series.retain(|_| { i += 1; i % 2 == 0 }); self.every *= 2; }
        }
    }
    pub fn drop(&mut self, d: crate::hitch::Drop) { if self.report.drops.len() < 200 { self.report.drops.push(d); } }
    pub fn finish(self) -> Report {
        let mut r = self.report;
        r.benchmark = self.benchmark;
        r.id = self.when.replace([':', ' '], "-");
        r.when = self.when;
        r.game = self.game;
        r.secs = self.t;
        r.fps = self.frames.fps();
        r.low1 = self.frames.low(0.01);
        r.low01 = self.frames.low(0.001);
        r.frame_ms = if r.fps > 0.0 { 1000.0 / r.fps } else { 0.0 };
        r.p99_ms = self.frames.percentile(0.99);
        r.stutters = self.frames.stutters;
        r.latency = self.latency.get();
        r.cpu = self.cpu.get().unwrap_or(0.0);
        r.core = self.core.get().unwrap_or(0.0);
        r.gpu = self.gpu.get();
        r.ping = self.ping.get();
        let hot = self.throttled * 10 > self.ticks.max(1);
        let l = limit(r.cpu, self.core.get().unwrap_or(0.0), r.gpu, r.ram_max / r.ram_total.max(0.1), r.vram_max.zip(r.vram_total).map(|(u, t)| u / t.max(0.1)), hot);
        r.bottleneck = l.label().into();
        r.advice = advice(&r, l);
        r
    }
}

fn advice(r: &Report, l: Limit) -> Vec<String> {
    let mut a: Vec<String> = vec![];
    let mut add = |s: &str| a.push(s.into());
    match l {
        Limit::Gpu => add("The graphics card is the limit. Turn on DLSS, FSR or XeSS, or lower shadows, reflections and ray tracing first."),
        Limit::Cpu => add("The processor is the limit. Lower view distance, crowd density and physics. Lowering resolution will not help."),
        Limit::Vram => add("Video memory is full. Lower texture quality by one step."),
        Limit::Ram => add("System memory is nearly full. Add more apps to the close list."),
        Limit::Heat => add("The graphics card slowed down because of heat. Clean dust, raise the fan curve or improve case airflow."),
        Limit::Capped => add("Hardware has room to spare. An FPS cap, V-Sync or the game itself sets the limit. Raise the cap or the graphics quality."),
        Limit::Unknown => {}
    }
    if r.fps > 0.0 && r.low1 < r.fps * 0.5 { add("Frame pacing is uneven: 1% lows are under half the average. A cap slightly below your average FPS usually feels smoother."); }
    if r.stutters as f32 > r.secs / 30.0 && r.stutters > 3 { add("Frequent stutters. If the game is on a hard drive, move it to an SSD, and let shaders finish compiling."); }
    if r.cpu_temp_max.is_some_and(|t| t >= 90.0) { add("CPU passed 90 °C. Check the cooler, thermal paste and airflow."); }
    if r.gpu_temp_max.is_some_and(|t| t >= 84.0) { add("GPU passed 84 °C. Raise the fan curve or clean the card."); }
    if r.ping.is_some_and(|p| p > 80.0) { add("Average ping was above 80 ms. Try a closer game server or a network cable."); }
    if r.fps == 0.0 { add("No frame data. Run the one-time setup so Vanta can read frame timing."); }
    a
}

pub fn now_text() -> String {
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

fn dir() -> std::path::PathBuf { let d = config::data_dir().join("reports"); let _ = std::fs::create_dir_all(&d); d }
pub fn save_report(r: &Report) -> std::io::Result<()> { std::fs::write(dir().join(format!("{}.json", r.id)), serde_json::to_vec(r)?) }
pub fn load_reports() -> Vec<Report> {
    let mut v: Vec<Report> = std::fs::read_dir(dir()).into_iter().flatten().flatten()
        .filter_map(|f| serde_json::from_slice(&std::fs::read(f.path()).ok()?).ok()).collect();
    v.sort_by(|a, b| b.id.cmp(&a.id));
    v.truncate(100);
    v
}
pub fn delete_report(id: &str) {
    if id.chars().all(|c| c.is_ascii_digit() || c == '-') { let _ = std::fs::remove_file(dir().join(format!("{id}.json"))); }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verdicts() {
        assert_eq!(limit(50.0, 70.0, Some(98.0), 0.5, Some(0.5), false), Limit::Gpu);
        assert_eq!(limit(60.0, 97.0, Some(60.0), 0.5, Some(0.5), false), Limit::Cpu);
        assert_eq!(limit(30.0, 50.0, Some(45.0), 0.5, Some(0.5), false), Limit::Capped);
        assert_eq!(limit(30.0, 50.0, Some(99.0), 0.5, Some(0.98), false), Limit::Vram);
        assert_eq!(limit(30.0, 50.0, None, 0.5, None, false), Limit::Unknown);
    }
    #[test]
    fn long_sessions_stay_small() {
        let mut s = Session::new("g", false);
        for _ in 0..20_000 { s.sample(&Hw::default(), 60.0, None, 1.0); }
        let r = s.finish();
        assert!(r.series.len() < 600);
        assert_eq!(r.secs, 20_000.0);
        assert_eq!(r.cpu_temp_max, None);
    }
}
