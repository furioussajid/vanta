//! A picture of the game with the old settings and one with the new, to compare them side by side.
use crate::{config, core::Core, replay, tuner::Stage, win};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, sync::{Arc, atomic::Ordering::Relaxed}, thread, time::{Duration, Instant}};

/// What belongs to a pair of pictures.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Pair { pub when: i64, pub before: Vec<(String, String)>, pub after: Vec<(String, String)>, /// FPS measured with each.
    pub fps: (f32, f32), /// Both were taken at nearly the same place.
    pub same: bool }

pub fn folder(id: &str) -> PathBuf { config::data_dir().join("views").join(id.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>()) }
pub fn load(id: &str) -> Option<Pair> { serde_json::from_slice(&fs::read(folder(id).join("pair.json")).ok()?).ok() }
fn save(id: &str, p: &Pair) -> std::io::Result<()> { fs::write(folder(id).join("pair.json"), serde_json::to_vec(p)?) }

/// Pictures with the old settings, waiting for the new one, and what the file said then.
#[derive(Default)]
pub struct Waiting { id: String, all: Vec<Vec<u8>>, read: Vec<(String, String)>, fps: f32 }

/// The game's picture, without anything of Vanta in it.
fn take() -> Option<Vec<u8>> {
    if win::rehearsal().is_some() { return fs::read(PathBuf::from(std::env::var_os("VANTA_FRONT")?).with_extension("jpg")).ok(); }
    // Vanta's cards are kept out of every capture. The FPS overlay is too, unless it is wanted in clips.
    replay::picture(1920, 2)
}

const W: usize = 64;
const H: usize = 36;
fn small(jpg: &[u8]) -> Option<Vec<f32>> { Some(image::load_from_memory(jpg).ok()?.resize_exact(W as u32, H as u32, image::imageops::FilterType::Triangle).to_rgb32f().into_raw()) }
/// 1 for the same picture, around 0 for unrelated ones. Colours count, brightness alone makes no difference.
fn alike(a: &[f32], b: &[f32]) -> f32 {
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
    let (ma, mb) = (mean(a), mean(b));
    let (mut ab, mut aa, mut bb) = (0.0, 1e-6, 1e-6);
    for (x, y) in a.iter().zip(b) { ab += (x - ma) * (y - mb); aa += (x - ma) * (x - ma); bb += (y - mb) * (y - mb); }
    ab / (aa * bb as f32).sqrt()
}

impl Core {
    /// Takes the pictures with the old settings: one now, and some more while the list is on the screen.
    /// Later the one that fits the new picture best is used.
    pub fn view_before(self: &Arc<Self>, id: &str, read: Vec<(String, String)>, fps: f32) {
        let (c, id) = (self.clone(), id.to_string());
        thread::spawn(move || {
            *c.views.lock().unwrap() = Waiting { id: id.clone(), read, fps, all: vec![] };
            let start = Instant::now();
            for at in [0, 5, 10, 20] {
                thread::sleep(Duration::from_secs_f32((at as f32 * crate::tuner::pace() - start.elapsed().as_secs_f32()).max(0.0)));
                let on = { let l = c.live.read().unwrap(); l.tune.game_id == id && (at == 0 || l.tune.stage == Stage::Plan && !l.tune.done.contains(&true)) };
                if !on { return; }
                if !c.game_front.load(Relaxed) { continue; }
                if let Some(p) = take() { let mut w = c.views.lock().unwrap(); if w.id != id { return; } w.all.push(p); }
            }
        });
    }
    /// Takes the picture with the new settings and keeps the pair.
    pub fn view_after(self: &Arc<Self>, id: &str, read: Vec<(String, String)>) {
        let (c, id) = (self.clone(), id.to_string());
        thread::spawn(move || {
            let (all, before, fps) = { let w = c.views.lock().unwrap(); if w.id != id || w.all.is_empty() || w.read == read { return; } (w.all.clone(), w.read.clone(), w.fps) };
            let Some(new) = take() else { return };
            let Some(n) = small(&new) else { return };
            let Some((best, how)) = all.iter().filter_map(|a| Some((a, alike(&small(a)?, &n)))).max_by(|a, b| a.1.total_cmp(&b.1)) else { return };
            let d = folder(&id);
            let ok = fs::create_dir_all(&d).and_then(|_| fs::write(d.join("before.jpg"), best)).and_then(|_| fs::write(d.join("after.jpg"), &new))
                .and_then(|_| save(&id, &Pair { when: crate::history::now(), before, after: read, fps: (fps, 0.0), same: how > 0.75 }));
            if ok.is_ok() { c.live.write().unwrap().tune.rev += 1; }
        });
    }
    /// Adds the FPS once the second measurement is done.
    pub fn view_fps(&self, id: &str, fps: f32) {
        if let Some(mut p) = load(id) && p.fps.1 == 0.0 { p.fps.1 = fps; let _ = save(id, &p); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_same_place_is_told_from_another() {
        let a: Vec<f32> = (0..W * H).map(|i| ((i % W) as f32 / 9.0).sin()).collect();
        let lighter: Vec<f32> = a.iter().map(|v| v * 0.7 + 0.2).collect();
        let other: Vec<f32> = (0..W * H).map(|i| ((i / W) as f32 / 5.0).cos()).collect();
        assert!(alike(&a, &lighter) > 0.99 && alike(&a, &other).abs() < 0.3);
    }
}
