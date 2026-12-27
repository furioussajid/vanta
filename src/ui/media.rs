//! Pictures and trailers from the web for a game's page. FFmpeg turns a trailer into plain pictures and
//! sound, so it plays inside the window without a browser.
use super::art::{download, json_text};
use crate::{frames::tool, win};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use std::{collections::{HashMap, VecDeque}, io::Read, process::{Child, Stdio}, sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU32, Ordering::Relaxed}, mpsc}, thread, time::{Duration, Instant}};

/// Pictures by link, kept while a game's page is open.
pub struct Pics { all: HashMap<String, Option<TextureHandle>>, tx: mpsc::Sender<(String, ColorImage)>, rx: mpsc::Receiver<(String, ColorImage)> }
impl Default for Pics { fn default() -> Self { let (tx, rx) = mpsc::channel(); Self { all: HashMap::new(), tx, rx } } }
impl Pics {
    /// The picture at about this width, or nothing while it loads.
    pub fn get(&mut self, ctx: &Context, url: &str, w: u32) -> Option<TextureHandle> {
        while let Ok((u, i)) = self.rx.try_recv() { if let Some(s) = self.all.get_mut(&u) { *s = Some(ctx.load_texture(&u, i, TextureOptions::LINEAR)); } }
        if let Some(t) = self.all.get(url) { return t.clone(); }
        self.all.insert(url.into(), None);
        let (tx, ctx, url) = (self.tx.clone(), ctx.clone(), url.to_string());
        thread::spawn(move || {
            let Some(i) = download(&url).ok().flatten().and_then(|b| image::load_from_memory(&b).ok()) else { return };
            let i = if i.width() > w { i.resize(w, u32::MAX, image::imageops::FilterType::Triangle) } else { i }.to_rgba8();
            let _ = tx.send((url, ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], &i)));
            ctx.request_repaint();
        });
        None
    }
    pub fn clear(&mut self) { if !self.all.is_empty() { *self = Self::default(); } }
}

pub const SIZE: [usize; 2] = [896, 504];
const FPS: f64 = 30.0;

#[derive(Default)]
struct Sound { queue: Mutex<VecDeque<f32>>, ended: AtomicBool }
/// A trailer that is playing. Dropping it stops everything.
pub struct Player {
    pub url: String, frames: mpsc::Receiver<Vec<Color32>>, next: Option<Vec<Color32>>, tex: Option<TextureHandle>, shown: u64,
    /// Time played before the last pause, and since when it runs.
    before: f64, since: Option<Instant>, paused: bool, opened: Instant,
    go: Arc<AtomicBool>, volume: Arc<AtomicU32>, sound: Arc<Sound>, kids: Arc<Mutex<Vec<Child>>>, stop: Arc<AtomicBool>, stream: Option<cpal::Stream>, pub ended: bool, pub failed: bool,
}

/// Video of at most 720 lines and the sound from a stream's list, as full links.
fn parts(list: &str, base: &str) -> Option<(String, Option<String>)> {
    let full = |u: &str| if u.starts_with("https://") { u.to_string() } else { format!("{}/{u}", base.split('?').next().unwrap_or(base).rsplit_once('/').map_or("", |x| x.0)) };
    let mut best: Option<(u32, &str)> = None;
    let mut sound = None;
    let mut lines = list.lines();
    while let Some(l) = lines.next() {
        if l.starts_with("#EXT-X-MEDIA:TYPE=AUDIO") { sound = l.split("URI=\"").nth(1).and_then(|x| x.split('"').next()).map(full); }
        if l.starts_with("#EXT-X-STREAM-INF") && let Some(u) = lines.next() {
            let h = l.split("RESOLUTION=").nth(1).and_then(|x| x.split(',').next()?.split('x').nth(1)?.parse().ok()).unwrap_or(0);
            let better = |old: u32| if h <= 720 { old > 720 || h > old } else { old > 720 && h < old };
            if best.is_none_or(|b| better(b.0)) { best = Some((h, u)); }
        }
    }
    Some((full(best?.1), sound))
}

impl Player {
    /// `level` 0 plays without opening the sound device at all.
    pub fn open(ctx: &Context, url: &str, level: f32) -> Self {
        let (tx, frames) = mpsc::sync_channel(6);
        let (go, stop, sound, kids) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)), Arc::new(Sound::default()), Arc::new(Mutex::new(vec![])));
        let volume = Arc::new(AtomicU32::new(level.to_bits()));
        let mut rate = 48_000;
        let stream = (level > 0.0).then(|| speaker(&sound, &go, &volume, &mut rate)).flatten();
        if stream.is_none() { sound.ended.store(true, Relaxed); }
        let loud = stream.is_some();
        let (s, k, st, c, u) = (sound.clone(), kids.clone(), stop.clone(), ctx.clone(), url.to_string());
        thread::spawn(move || {
            let run = |args: &[String]| -> Option<std::process::ChildStdout> {
                let mut all = k.lock().unwrap();
                if st.load(Relaxed) { return None; }
                let mut p = win::quiet(tool("ffmpeg.exe")?).args(["-loglevel", "quiet", "-nostdin"]).args(args).stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped()).spawn().ok()?;
                let o = p.stdout.take();
                all.push(p);
                o
            };
            let list = json_text(&u).ok().and_then(|t| parts(&t, &u));
            let (video, audio) = list.unwrap_or((u.clone(), Some(u)));
            let mut heard = None;
            if loud && let Some(a) = audio && let Some(mut o) = run(&["-i".into(), a, "-vn".into(), "-f".into(), "f32le".into(), "-ac".into(), "2".into(), "-ar".into(), rate.to_string(), "-".into()]) {
                let (s, st) = (s.clone(), st.clone());
                heard = Some(thread::spawn(move || {
                    let mut b = [0u8; 16384];
                    while !st.load(Relaxed) && o.read_exact(&mut b).is_ok() {
                        // About two seconds ahead is plenty.
                        while s.queue.lock().unwrap().len() > rate as usize * 4 && !st.load(Relaxed) { thread::sleep(Duration::from_millis(20)); }
                        s.queue.lock().unwrap().extend(b.chunks_exact(4).map(|x| f32::from_le_bytes(x.try_into().unwrap())));
                    }
                    s.ended.store(true, Relaxed);
                }));
            } else { s.ended.store(true, Relaxed); }
            let [w, h] = SIZE;
            // Bars instead of stretching for unusual shapes.
            let shape = format!("fps={FPS},scale={w}:{h}:force_original_aspect_ratio=decrease:flags=fast_bilinear,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2");
            if let Some(mut o) = run(&["-hwaccel".into(), "d3d11va".into(), "-i".into(), video, "-an".into(), "-vf".into(), shape, "-pix_fmt".into(), "rgba".into(), "-f".into(), "rawvideo".into(), "-".into()]) {
                let mut b = vec![0u8; w * h * 4];
                let mut first = true;
                while o.read_exact(&mut b).is_ok() {
                    if tx.send(b.chunks_exact(4).map(|p| Color32::from_rgb(p[0], p[1], p[2])).collect()).is_err() { break; }
                    // The window asks for the later ones itself, at the right time.
                    if std::mem::take(&mut first) { c.request_repaint(); }
                }
            }
            drop(tx);
            c.request_repaint();
            if let Some(h) = heard { let _ = h.join(); }
        });
        Self { url: url.into(), frames, next: None, tex: None, shown: 0, before: 0.0, since: None, paused: false, opened: Instant::now(), go, volume, sound, kids, stop, stream, ended: false, failed: false }
    }
    pub fn has_sound(&self) -> bool { self.stream.is_some() }
    pub fn set_level(&self, v: f32) { self.volume.store(v.to_bits(), Relaxed); }
    pub fn paused(&self) -> bool { self.paused }
    pub fn time(&self) -> f64 { self.before + self.since.map_or(0.0, |s| s.elapsed().as_secs_f64()) }
    pub fn pause(&mut self, on: bool) {
        if on == self.paused { return; }
        self.paused = on;
        if on { self.before = self.time(); self.since = None; } else if self.tex.is_some() { self.since = Some(Instant::now()); }
        self.go.store(self.since.is_some(), Relaxed);
    }
    /// The picture for this moment. Nothing until the first one is there.
    pub fn frame(&mut self, ctx: &Context) -> Option<TextureHandle> {
        if self.ended || self.failed { return self.tex.clone(); }
        let mut newest = None;
        loop {
            if self.next.is_none() {
                self.next = match self.frames.try_recv() {
                    Ok(f) => Some(f),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(_) => { if self.tex.is_none() && newest.is_none() { self.failed = true; } else { self.ended = true; } self.go.store(false, Relaxed); None }
                };
            }
            if self.next.is_none() { break; }
            // Picture and sound start together.
            if self.since.is_none() && !self.paused && (self.sound.ended.load(Relaxed) || !self.sound.queue.lock().unwrap().is_empty() || self.opened.elapsed().as_secs() > 6) { self.since = Some(Instant::now()); self.go.store(true, Relaxed); }
            if (self.since.is_none() || self.shown as f64 / FPS > self.time()) && !(self.shown == 0 && self.tex.is_none()) { break; }
            newest = self.next.take();
            self.shown += 1;
        }
        if let Some(f) = newest {
            let i = ColorImage::new(SIZE, f);
            match &mut self.tex { Some(t) => t.set(i, TextureOptions::LINEAR), None => self.tex = Some(ctx.load_texture("trailer", i, TextureOptions::LINEAR)) }
        }
        if !self.ended && !self.paused { ctx.request_repaint_after(Duration::from_secs_f64(if self.since.is_some() { (self.shown as f64 / FPS - self.time()).clamp(0.004, 0.034) } else { 0.1 })); }
        self.tex.clone()
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        self.stream = None;
        for k in self.kids.lock().unwrap().iter_mut() { let _ = k.kill(); let _ = k.wait(); }
    }
}

fn speaker(s: &Arc<Sound>, go: &Arc<AtomicBool>, volume: &Arc<AtomicU32>, rate: &mut u32) -> Option<cpal::Stream> {
    let dev = cpal::default_host().default_output_device()?;
    let c = dev.default_output_config().ok()?;
    if c.sample_format() != cpal::SampleFormat::F32 { return None; }
    *rate = c.sample_rate();
    let n = c.channels() as usize;
    let (s, go, volume) = (s.clone(), go.clone(), volume.clone());
    let stream = dev.build_output_stream(c.config(), move |out: &mut [f32], _: &_| {
        let v = f32::from_bits(volume.load(Relaxed)).clamp(0.0, 1.0).powi(2);
        let mut q = s.queue.lock().unwrap();
        for f in out.chunks_mut(n) {
            f.fill(0.0);
            if go.load(Relaxed) && let (Some(a), Some(b)) = (q.pop_front(), q.pop_front()) { if n == 1 { f[0] = (a + b) / 2.0 * v; } else { f[0] = a * v; f[1] = b * v; } }
        }
    }, |_| {}, None).ok()?;
    stream.play().ok()?;
    Some(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chooses_a_fitting_stream() {
        let t = "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio\",URI=\"a.m3u8\"\n#EXT-X-STREAM-INF:BANDWIDTH=5,RESOLUTION=1920x1080,X\nv0.m3u8\n#EXT-X-STREAM-INF:RESOLUTION=1280x720,X\nv1.m3u8\n#EXT-X-STREAM-INF:RESOLUTION=640x360,X\nv3.m3u8";
        assert_eq!(parts(t, "https://v.example/x/list.m3u8?t=1"), Some(("https://v.example/x/v1.m3u8".into(), Some("https://v.example/x/a.m3u8".into()))));
        assert_eq!(parts("nothing", "https://v.example/x"), None);
    }
}
