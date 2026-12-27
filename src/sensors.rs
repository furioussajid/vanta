//! Hardware readings. A value that cannot be read is `None`, never a guess.
use crate::win::Shared;
use libloading::Library;
use serde::{Deserialize, Serialize};
use std::ffi::{c_char, c_void};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Hw {
    pub cpu: f32,
    pub cpu_max_core: f32,
    pub cpu_temp: Option<f32>,
    pub ram_used: f32,
    pub ram_total: f32,
    pub gpu_name: String,
    pub gpu: Option<f32>,
    pub gpu_temp: Option<f32>,
    pub gpu_power: Option<f32>,
    pub gpu_clock: Option<f32>,
    pub vram_used: Option<f32>,
    pub vram_total: Option<f32>,
    pub gpu_throttle: Option<String>,
}

#[link(name = "ntdll")]
unsafe extern "system" { fn NtQuerySystemInformation(class: u32, info: *mut c_void, len: u32, ret: *mut u32) -> i32; }
#[repr(C)] #[derive(Clone, Copy, Default)]
struct CoreTimes { idle: i64, kernel: i64, user: i64, dpc: i64, interrupt: i64, count: u32 }

type Dev = *mut c_void;
struct Nvml { lib: Library, dev: Dev, name: String }
unsafe impl Send for Nvml {}
#[repr(C)] #[derive(Default)] struct Util { gpu: u32, mem: u32 }
#[repr(C)] #[derive(Default)] struct Mem { total: u64, free: u64, used: u64 }

impl Nvml {
    fn new() -> Option<Self> {
        unsafe {
            let sys = std::env::var("SystemRoot").ok()?;
            let lib = Library::new(format!(r"{sys}\System32\nvml.dll")).ok()?;
            if lib.get::<unsafe extern "C" fn() -> i32>(b"nvmlInit_v2").ok()?() != 0 { return None; }
            let mut dev = std::ptr::null_mut();
            if lib.get::<unsafe extern "C" fn(u32, *mut Dev) -> i32>(b"nvmlDeviceGetHandleByIndex_v2").ok()?(0, &mut dev) != 0 { return None; }
            let mut b = [0u8; 96];
            lib.get::<unsafe extern "C" fn(Dev, *mut c_char, u32) -> i32>(b"nvmlDeviceGetName").ok()?(dev, b.as_mut_ptr() as *mut c_char, 96);
            let name = String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(0)]).into_owned();
            Some(Self { lib, dev, name })
        }
    }
    fn get<T: Default>(&self, f: &[u8]) -> Option<T> {
        let mut v = T::default();
        unsafe { (self.lib.get::<unsafe extern "C" fn(Dev, *mut T) -> i32>(f).ok()?(self.dev, &mut v) == 0).then_some(v) }
    }
    fn get1(&self, f: &[u8], arg: u32) -> Option<u32> {
        let mut v = 0;
        unsafe { (self.lib.get::<unsafe extern "C" fn(Dev, u32, *mut u32) -> i32>(f).ok()?(self.dev, arg, &mut v) == 0).then_some(v) }
    }
    fn read(&self, hw: &mut Hw) {
        hw.gpu_name = self.name.clone();
        hw.gpu = self.get::<Util>(b"nvmlDeviceGetUtilizationRates").map(|u| u.gpu as f32);
        hw.gpu_temp = self.get1(b"nvmlDeviceGetTemperature", 0).map(|t| t as f32);
        hw.gpu_clock = self.get1(b"nvmlDeviceGetClockInfo", 0).map(|t| t as f32);
        hw.gpu_power = self.get::<u32>(b"nvmlDeviceGetPowerUsage").map(|p| p as f32 / 1000.0);
        if let Some(m) = self.get::<Mem>(b"nvmlDeviceGetMemoryInfo") { hw.vram_used = Some(gb(m.used)); hw.vram_total = Some(gb(m.total)); }
        let r = self.get::<u64>(b"nvmlDeviceGetCurrentClocksThrottleReasons").unwrap_or(0);
        // Bits from nvml.h: 0x20 software thermal, 0x40 hardware thermal, 0x80 hardware power brake.
        hw.gpu_throttle = if r & 0x60 != 0 { Some("GPU is slowing down because of heat".into()) }
            else if r & 0x80 != 0 { Some("GPU is slowing down: power supply limit".into()) } else { None };
    }
}

fn gb(b: u64) -> f32 { b as f32 / 1_073_741_824.0 }

pub struct Sensors { prev: Vec<CoreTimes>, nvml: Option<Nvml>, tried: bool }

impl Sensors {
    pub fn new() -> Self { Self { prev: core_times(), nvml: None, tried: false } }

    pub fn read(&mut self) -> Hw {
        // Opened on first use: it takes 16 MB and the driver never gives that back.
        if !self.tried { self.tried = true; self.nvml = Nvml::new(); }
        let mut hw = Hw::default();
        let now = core_times();
        if now.len() == self.prev.len() && !now.is_empty() {
            let load: Vec<f32> = now.iter().zip(&self.prev).map(|(n, p)| {
                // Kernel time already includes idle time.
                let total = (n.kernel - p.kernel) + (n.user - p.user);
                if total <= 0 { 0.0 } else { (100.0 * (total - (n.idle - p.idle)) as f32 / total as f32).clamp(0.0, 100.0) }
            }).collect();
            hw.cpu = load.iter().sum::<f32>() / load.len() as f32;
            hw.cpu_max_core = load.iter().copied().fold(0.0, f32::max);
        }
        self.prev = now;
        unsafe {
            let mut m: MEMORYSTATUSEX = std::mem::zeroed();
            m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
            if GlobalMemoryStatusEx(&mut m) != 0 { hw.ram_total = gb(m.ullTotalPhys); hw.ram_used = gb(m.ullTotalPhys - m.ullAvailPhys); }
        }
        if let Some(n) = &self.nvml { n.read(&mut hw); }
        afterburner(&mut hw);
        hw
    }
}

fn core_times() -> Vec<CoreTimes> {
    let mut v = vec![CoreTimes::default(); 256];
    let mut len = 0;
    let r = unsafe { NtQuerySystemInformation(8, v.as_mut_ptr() as *mut c_void, (v.len() * size_of::<CoreTimes>()) as u32, &mut len) };
    v.truncate(if r == 0 { len as usize / size_of::<CoreTimes>() } else { 0 });
    v
}

/// MSI Afterburner publishes CPU temperature without needing admin rights.
/// It also fills in GPU values on cards that NVML does not cover.
fn afterburner(hw: &mut Hw) {
    let Some(m) = Shared::open("MAHMSharedMemory", false) else { return };
    if m.u32(0) != u32::from_be_bytes(*b"MAHM") || m.u32(4) < 0x20000 { return; }
    let (head, n, size) = (m.u32(8) as usize, m.u32(12).min(512) as usize, m.u32(16) as usize);
    for i in 0..n {
        let e = head + i * size;
        let v = m.f32(e + 1300);
        if !v.is_finite() || v >= f32::MAX || m.u32(e + 1316) > 0 && m.u32(e + 1316) != u32::MAX { continue; }
        match m.u32(e + 1320) {
            0x80 if v > 0.0 => hw.cpu_temp = Some(v),
            0x00 if v > 0.0 => { hw.gpu_temp.get_or_insert(v); }
            0x30 => { hw.gpu.get_or_insert(v); }
            0x20 => { hw.gpu_clock.get_or_insert(v); }
            0x31 => { hw.vram_used.get_or_insert(v / 1024.0); }
            _ => {}
        }
    }
}
