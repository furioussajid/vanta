//! Start and stop sounds, synthesised in code so nothing has to be shipped.
use std::{f32::consts::TAU, sync::{Mutex, OnceLock}};
use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

const RATE: f32 = 44_100.0;
#[derive(Clone, Copy)]
pub enum Kind { Hit, Fall }

struct Noise(u32);
impl Noise { fn next(&mut self) -> f32 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 17; self.0 ^= self.0 << 5; self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0 } }

/// Three detuned saws, the core of the engine tone.
fn saws(phase: &mut [f32; 3], f: f32) -> f32 {
    let mut s = 0.0;
    for (p, d) in phase.iter_mut().zip([0.994, 1.0, 1.007]) { *p = (*p + f * d / RATE).fract(); s += *p * 2.0 - 1.0; }
    s / 3.0
}

fn render(k: Kind) -> Vec<[f32; 2]> {
    let secs = match k { Kind::Hit => 1.15, Kind::Fall => 0.45 };
    let n = (secs * RATE) as usize;
    let (mut ph, mut low, mut low2, mut hp, mut noise, mut sub) = ([0.0; 3], 0.0, 0.0, 0.0, Noise(0x9e37_79b9), 0.0f32);
    let mut out: Vec<[f32; 2]> = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / RATE;
        let x = t / secs;
        let v = match k {
            Kind::Hit => {
                sub = (sub + (38.0 + 130.0 * (-t * 16.0).exp()) / RATE).fract();
                let boom = (sub * TAU).sin() * (-t * 5.0).exp();
                let w = noise.next(); hp += 0.3 * (w - hp);
                let crack = (w - hp) * (-t * 26.0).exp() * 0.55 + hp * (-t * 6.0).exp() * 0.16;
                // Open fifths and a ninth, swelling in behind the impact.
                let mut c = [0.0; 2];
                for (j, f) in [220.0, 329.63, 440.0, 493.88, 659.26].into_iter().enumerate() {
                    let env = (t * 30.0).min(1.0) * (-t * 3.6).exp() * 0.085;
                    let d = 1.0 + 0.0016 * (j as f32 - 2.0);
                    c[0] += ((TAU * f * d * t).sin() + 0.35 * (TAU * 2.0 * f * t).sin()) * env;
                    c[1] += ((TAU * f / d * t).sin() + 0.35 * (TAU * 2.0 * f * d * t).sin()) * env;
                }
                [boom * 0.8 + crack + c[0], boom * 0.8 + crack + c[1]]
            }
            Kind::Fall => {
                let s = saws(&mut ph, 190.0 * 2f32.powf(-x * 2.4));
                let c = 0.20 * (1.0 - x).powi(2) + 0.008;
                low += c * (s - low); low2 += c * (low - low2);
                let v = low2 * (1.0 - x).powf(1.3) * (t * 60.0).min(1.0);
                [v, v]
            }
        };
        out.push(v);
    }
    // Short cross-fed echoes give the tail some space.
    let taps = [(0.043, 0.24), (0.071, 0.19), (0.113, 0.14)];
    for i in 0..n { for (d, g) in taps { let j = (d * RATE) as usize; if i >= j { let p = out[i - j]; out[i][0] += p[1] * g; out[i][1] += p[0] * g; } } }
    let fade = (0.15 * RATE) as usize;
    for i in 0..fade.min(n) { let g = i as f32 / fade as f32; out[n - 1 - i][0] *= g; out[n - 1 - i][1] *= g; }
    let peak = out.iter().flatten().fold(0.0f32, |a, b| a.max(b.abs())).max(0.001);
    let level = match k { Kind::Hit => 0.62, Kind::Fall => 0.36 };
    for s in out.iter_mut().flatten() { *s = (*s / peak * 1.3).tanh() / 1.3f32.tanh() * level; }
    out
}

fn wav(k: Kind) -> &'static [u8] {
    static W: [OnceLock<Vec<u8>>; 2] = [OnceLock::new(), OnceLock::new()];
    W[k as usize].get_or_init(|| {
        let s = render(k);
        let n = s.len() as u32 * 4;
        let mut b = Vec::with_capacity(44 + n as usize);
        b.extend(b"RIFF"); b.extend((36 + n).to_le_bytes()); b.extend(b"WAVEfmt "); b.extend(16u32.to_le_bytes()); b.extend(1u16.to_le_bytes()); b.extend(2u16.to_le_bytes());
        b.extend(44_100u32.to_le_bytes()); b.extend(176_400u32.to_le_bytes()); b.extend(4u16.to_le_bytes()); b.extend(16u16.to_le_bytes()); b.extend(b"data"); b.extend(n.to_le_bytes());
        for v in s.iter().flatten() { b.extend(((v * 32767.0) as i16).to_le_bytes()); }
        b
    })
}
/// Prepares the sounds ahead of time so the first click has no delay.
pub fn warm() { for k in [Kind::Hit, Kind::Fall] { wav(k); } }
/// `level` goes from 0 (silent) to 1.
pub fn play(k: Kind, level: f32) {
    // Ten steps, each made once. Windows reads the memory while playing, so it is never freed.
    static MADE: Mutex<Vec<((u8, u8), &'static [u8])>> = Mutex::new(vec![]);
    let step = (level.clamp(0.0, 1.0) * 10.0).round() as u8;
    if step == 0 { return; }
    let data = if step == 10 { wav(k) } else {
        let mut made = MADE.lock().unwrap();
        match made.iter().find(|m| m.0 == (k as u8, step)) {
            Some(m) => m.1,
            None => {
                let mut b = wav(k).to_vec();
                // Squared, because ears hear loudness that way.
                let g = (step as f32 / 10.0).powi(2);
                for s in b[44..].chunks_exact_mut(2) { let v = (i16::from_le_bytes([s[0], s[1]]) as f32 * g) as i16; s.copy_from_slice(&v.to_le_bytes()); }
                let b: &'static [u8] = b.leak();
                made.push(((k as u8, step), b));
                b
            }
        }
    };
    unsafe { PlaySoundW(data.as_ptr() as *const u16, std::ptr::null_mut(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sounds_are_clean() {
        for k in [Kind::Hit, Kind::Fall] {
            let s = render(k);
            assert!(s.iter().flatten().all(|v| v.is_finite() && v.abs() < 0.9));
            // Starts and ends quietly, so there are no clicks.
            assert!(s.last().unwrap()[0].abs() < 0.01);
            if let Ok(d) = std::env::var("VANTA_SHOTS") { std::fs::write(format!("{d}/sound_{}.wav", k as usize), wav(k)).unwrap(); }
        }
    }
}
