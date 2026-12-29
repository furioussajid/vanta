//! Instant replay. FFmpeg encodes the screen on the GPU and pipes it here; the
//! last seconds stay in memory, so nothing touches the disk until you save.
use crate::{analysis::now_text, config::{self, Config}, frames::tool, win};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, fs, io::{Read, Write}, path::{Path, PathBuf}, process::{Child, Stdio},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};

const TS: usize = 188;

// ---- video ring -----------------------------------------------------------
#[derive(Default)]
struct Video { head: Vec<u8>, data: VecDeque<u8>, dropped: u64, keys: VecDeque<(u64, Instant, u64)>, last_pts: u64, last_at: Option<Instant> }

/// 90 kHz timestamp from the start of a video packet.
fn pts(pkt: &[u8]) -> Option<u64> {
    let start = if pkt[3] & 0x20 != 0 { 5 + pkt[4] as usize } else { 4 };
    let p = pkt.get(start..start + 14)?;
    if p[..3] != [0, 0, 1] || p[7] & 0x80 == 0 { return None; }
    Some(((p[9] as u64 >> 1) & 7) << 30 | (p[10] as u64) << 22 | (p[11] as u64 >> 1) << 15 | (p[12] as u64) << 7 | p[13] as u64 >> 1)
}

impl Video {
    /// `pkt` is one 188-byte MPEG-TS packet.
    fn push(&mut self, pkt: &[u8], now: Instant, keep: Duration) {
        let pid = (pkt[1] as u16 & 0x1f) << 8 | pkt[2] as u16;
        // PAT and PMT describe the stream and must lead every saved clip.
        if (pid == 0 || pid == 0x1000) && self.head.len() < TS * 2 { self.head.extend(pkt); }
        if pid == 0x100 && pkt[1] & 0x40 != 0 && let Some(t) = pts(pkt) {
            self.last_pts = t;
            self.last_at = Some(now);
            let key = pkt[3] & 0x20 != 0 && pkt[4] > 0 && pkt[5] & 0x40 != 0;
            if key { self.keys.push_back((self.dropped + self.data.len() as u64, now, t)); }
        }
        self.data.extend(pkt);
        // Keep one keyframe older than the window so a clip is never short.
        while self.keys.len() > 1 && now - self.keys[1].1 >= keep {
            self.keys.pop_front();
            let n = (self.keys[0].0 - self.dropped) as usize;
            self.data.drain(..n);
            self.dropped += n as u64;
        }
    }
    /// Bytes, length in seconds and the moment the last frame arrived.
    fn clip(&self, fps: u32) -> Option<(Vec<u8>, f64, Instant)> {
        let k = self.keys.front()?;
        let mut v = self.head.clone();
        v.extend(self.data.iter().skip((k.0 - self.dropped) as usize));
        Some((v, (self.last_pts.wrapping_sub(k.2) & 0x1_ffff_ffff) as f64 / 90_000.0 + 1.0 / fps as f64, self.last_at?))
    }
}

// ---- audio ring -----------------------------------------------------------
struct Audio { rate: u32, channels: usize, chunks: VecDeque<(Instant, Vec<i16>)>, keep: Duration }
type Track = Arc<Mutex<Audio>>;

impl Audio {
    fn push(&mut self, end: Instant, data: impl Iterator<Item = f32>) {
        self.chunks.push_back((end, data.map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16).collect()));
        while self.chunks.front().is_some_and(|c| end - c.0 > self.keep) { self.chunks.pop_front(); }
    }
    /// Cuts `secs` ending at `end`, filling gaps with silence. Windows sends
    /// nothing at all while no sound plays, so gaps are normal.
    fn cut(&self, end: Instant, secs: f64) -> Vec<i16> {
        let frames = (secs * self.rate as f64) as i64;
        let mut out = vec![0i16; frames as usize * 2];
        let mut cursor: Option<i64> = None;
        for (at, c) in &self.chunks {
            let n = (c.len() / self.channels) as i64;
            let end_off = if *at >= end { (*at - end).as_secs_f64() } else { -(end - *at).as_secs_f64() };
            let ideal = frames + (end_off * self.rate as f64) as i64 - n;
            // Callback timing wobbles; only a real gap moves the write position.
            let pos = match cursor { Some(c) if (c - ideal).abs() < self.rate as i64 / 20 => c, _ => ideal };
            cursor = Some(pos + n);
            for i in 0..n {
                let o = pos + i;
                if o < 0 || o >= frames { continue; }
                let f = &c[i as usize * self.channels..][..self.channels];
                let (l, r) = match f { [m] => (*m, *m), [l, r] => (*l, *r),
                    // Surround: add the centre channel, where dialogue lives.
                    [l, r, c, ..] => { let c = *c as i32 * 7 / 10; ((*l as i32 + c).clamp(-32768, 32767) as i16, (*r as i32 + c).clamp(-32768, 32767) as i16) }
                    [] => (0, 0) };
                out[o as usize * 2] = l;
                out[o as usize * 2 + 1] = r;
            }
        }
        out
    }
}

fn listen(loopback: bool, keep: Duration, broken: Arc<AtomicBool>) -> Result<(cpal::Stream, Track), String> {
    let host = cpal::default_host();
    let dev = if loopback { host.default_output_device() } else { host.default_input_device() }.ok_or("no audio device")?;
    // Reading from an output device makes WASAPI record what it plays.
    let cfg = if loopback { dev.default_output_config() } else { dev.default_input_config() }.map_err(|e| e.to_string())?;
    let track = Arc::new(Mutex::new(Audio { rate: cfg.sample_rate(), channels: cfg.channels() as usize, chunks: VecDeque::new(), keep }));
    let t = track.clone();
    let err = move |e: cpal::Error| { 
        // Only a lost device needs a restart. Short glitches (Xrun) heal by themselves.
        if matches!(e.kind(), cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated | cpal::ErrorKind::HostUnavailable) { broken.store(true, Ordering::Relaxed) }
     };
    let c = cfg.config();
    let s = match cfg.sample_format() {
        cpal::SampleFormat::F32 => dev.build_input_stream(c, move |d: &[f32], _: &_| t.lock().unwrap().push(Instant::now(), d.iter().copied()), err, None),
        cpal::SampleFormat::I16 => dev.build_input_stream(c, move |d: &[i16], _: &_| t.lock().unwrap().push(Instant::now(), d.iter().map(|s| *s as f32 / 32768.0)), err, None),
        cpal::SampleFormat::I32 => dev.build_input_stream(c, move |d: &[i32], _: &_| t.lock().unwrap().push(Instant::now(), d.iter().map(|s| *s as f32 / 2_147_483_648.0)), err, None),
        f => return Err(format!("audio format {f:?} is not supported")),
    }.map_err(|e| e.to_string())?;
    s.play().map_err(|e| e.to_string())?;
    Ok((s, track))
}

fn write_wav(path: &Path, rate: u32, pcm: &[i16]) -> std::io::Result<()> {
    let n = (pcm.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + n as usize);
    b.extend(b"RIFF"); b.extend((36 + n).to_le_bytes()); b.extend(b"WAVEfmt "); b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes()); b.extend(2u16.to_le_bytes()); b.extend(rate.to_le_bytes()); b.extend((rate * 4).to_le_bytes());
    b.extend(4u16.to_le_bytes()); b.extend(16u16.to_le_bytes()); b.extend(b"data"); b.extend(n.to_le_bytes());
    pcm.iter().for_each(|s| b.extend(s.to_le_bytes()));
    fs::write(path, b)
}

// ---- encoder choice -------------------------------------------------------
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Encoder { pub codec: String, pub adapter: u32 }

fn encoder_args(e: &Encoder, fps: u32, q: u32) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-init_hw_device"].map(String::from).into();
    a.extend([format!("d3d11va=dx:{}", e.adapter), "-filter_hw_device".into(), "dx".into(), "-f".into(), "lavfi".into(), "-i".into()]);
    let grab = format!("ddagrab=framerate={fps}");
    let q = q.to_string();
    // HEVC everywhere it exists: about 40% smaller than H.264 at the same quality.
    let (src, opts): (String, Vec<&str>) = match e.codec.as_str() {
        c if c.ends_with("_nvenc") => (grab, vec!["-preset", "p5", "-tune", "hq", "-rc", "vbr", "-cq", &q, "-b:v", "0", "-maxrate", "30M", "-bufsize", "30M", "-bf", "0", "-delay", "0"]),
        c if c.ends_with("_amf") => (grab, vec!["-usage", "transcoding", "-quality", "balanced", "-rc", "cqp", "-qp_i", &q, "-qp_p", &q]),
        _ => (format!("{grab},hwdownload,format=bgra,format=nv12"), vec!["-hw_encoding", "1", "-b:v", "15M"]),
    };
    a.extend([src, "-c:v".into(), e.codec.clone()]);
    a.extend(opts.into_iter().map(String::from));
    a.extend(["-g".into(), fps.to_string()]);
    a
}

fn find_encoder(fps: u32) -> Option<Encoder> {
    if let Some(e) = config::load::<Encoder>("encoder.json") { return Some(e); }
    let ff = tool("ffmpeg.exe")?;
    for codec in ["hevc_nvenc", "hevc_amf", "hevc_mf", "h264_nvenc", "h264_amf", "h264_mf"] {
        for adapter in 0..2 {
            let e = Encoder { codec: codec.into(), adapter };
            let ok = win::quiet(&ff).args(encoder_args(&e, fps, 28)).args(["-frames:v", "10", "-f", "null", "-"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
            if ok.is_ok_and(|s| s.success()) { let _ = config::save("encoder.json", &e); return Some(e); }
        }
    }
    None
}

// ---- recorder -------------------------------------------------------------
struct Live { video: Arc<Mutex<Video>>, game: Option<Track>, mic: Option<Track>, fps: u32 }
#[derive(Default)]
struct Shared { live: Option<Live>, status: String }
pub struct Recorder { stop: Arc<AtomicBool>, shared: Arc<Mutex<Shared>>, thread: Option<std::thread::JoinHandle<()>> }

struct Kill(Child);
impl Drop for Kill { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }

impl Recorder {
    pub fn start(cfg: &Config) -> Self {
        let (stop, shared) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(Shared { live: None, status: "Starting".into() })));
        let (s, sh, cfg) = (stop.clone(), shared.clone(), cfg.clone());
        Self { thread: Some(std::thread::spawn(move || run(cfg, s, sh))), stop, shared }
    }
    pub fn status(&self) -> String { self.shared.lock().unwrap().status.clone() }

    /// Saves the last seconds. Returns the clip folder and its real length.
    pub fn save(&self, dir: &str, game: &str) -> Result<(PathBuf, f64), String> {
        let ((video, secs, end), fps, tracks) = {
            let s = self.shared.lock().unwrap();
            let l = s.live.as_ref().ok_or_else(|| s.status.clone())?;
            let v = l.video.lock().unwrap().clip(l.fps).ok_or("Nothing recorded yet. Try again in a second.")?;
            (v, l.fps, [("game.wav", l.game.clone()), ("mic.wav", l.mic.clone())])
        };
        let _ = fps;
        let name: String = game.chars().map(|c| if c.is_alphanumeric() || " -_'".contains(c) { c } else { '_' }).collect();
        let name = name.trim().trim_end_matches('.');
        let out = Path::new(dir).join(if name.is_empty() { "Desktop" } else { name }).join(now_text().replace(':', "-").replace(' ', "_"));
        let io = |e: std::io::Error| format!("Could not save the clip: {e}");
        fs::create_dir_all(&out).map_err(io)?;
        let mut game_audio = false;
        for (file, t) in tracks {
            let Some(t) = t else { continue };
            // Give the sound card a moment to deliver the final slice.
            if file == "game.wav" { std::thread::sleep(Duration::from_millis(60)); }
            let a = t.lock().unwrap();
            let (pcm, rate) = (a.cut(end, secs), a.rate);
            drop(a);
            write_wav(&out.join(file), rate, &pcm).map_err(io)?;
            game_audio |= file == "game.wav";
        }
        let ts = out.join("video.ts");
        fs::File::create(&ts).and_then(|mut f| f.write_all(&video)).map_err(io)?;
        let ff = tool("ffmpeg.exe").ok_or("ffmpeg.exe is missing")?;
        let mut c = win::quiet(&ff);
        c.args(["-hide_banner", "-loglevel", "error", "-y", "-i"]).arg(&ts);
        if game_audio { c.arg("-i").arg(out.join("game.wav")).args(["-map", "0:v", "-map", "1:a", "-c:a", "aac", "-b:a", "192k"]); }
        let hevc = config::load::<Encoder>("encoder.json").is_some_and(|e| e.codec.starts_with("hevc"));
        c.args(["-c:v", "copy", "-movflags", "+faststart"]);
        if hevc { c.args(["-tag:v", "hvc1"]); }
        let r = c.arg(out.join("clip.mp4")).stdin(Stdio::null()).output().map_err(io)?;
        if !r.status.success() { return Err(format!("Could not finish the clip: {}", String::from_utf8_lossy(&r.stderr).trim())); }
        let _ = fs::remove_file(&ts);
        let _ = win::quiet(&ff).args(["-hide_banner", "-loglevel", "error", "-y", "-ss", &format!("{:.1}", secs / 2.0), "-i"]).arg(out.join("clip.mp4"))
            .args(["-frames:v", "1", "-vf", "scale=384:-2"]).arg(out.join("thumb.png")).stdin(Stdio::null()).status();
        Ok((out, secs))
    }
}
impl Drop for Recorder {
    fn drop(&mut self) { self.stop.store(true, Ordering::Relaxed); if let Some(t) = self.thread.take() { let _ = t.join(); } }
}

fn run(cfg: Config, stop: Arc<AtomicBool>, shared: Arc<Mutex<Shared>>) {
    let set = |s: &str| shared.lock().unwrap().status = s.into();
    let Some(ff) = tool("ffmpeg.exe") else { return set("ffmpeg.exe is missing from the tools folder") };
    let Some(enc) = find_encoder(cfg.replay_fps) else { return set("No working video encoder found on this PC") };
    let keep = Duration::from_secs(cfg.replay_secs as u64);
    let mut fails = 0;
    while !stop.load(Ordering::Relaxed) {
        let broken = Arc::new(AtomicBool::new(false));
        let game = listen(true, keep + Duration::from_secs(4), broken.clone());
        let mic = if cfg.replay_mic { listen(false, keep + Duration::from_secs(4), broken.clone()).map(Some) } else { Ok(None) };
        let note = match (&game, &mic) {
            (Err(e), _) => format!("Recording without game sound: {e}"),
            (_, Err(e)) => format!("Recording without microphone: {e}"),
            _ => "Ready".into(),
        };
        let child = win::quiet(&ff).args(encoder_args(&enc, cfg.replay_fps, cfg.replay_quality)).args(["-f", "mpegts", "-flush_packets", "1", "pipe:1"])
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
        let Ok(mut child) = child else { return set("FFmpeg could not start") };
        let mut out = child.stdout.take().unwrap();
        let mut child = Kill(child);
        let video = Arc::new(Mutex::new(Video::default()));
        let v = video.clone();
        let reader = std::thread::spawn(move || {
            let mut buf = vec![0u8; TS * 512];
            let mut have = 0;
            while let Ok(n) = out.read(&mut buf[have..]) {
                if n == 0 { break; }
                have += n;
                let whole = have / TS * TS;
                let now = Instant::now();
                { let mut v = v.lock().unwrap(); buf[..whole].chunks_exact(TS).filter(|p| p[0] == 0x47).for_each(|p| v.push(p, now, keep)); }
                buf.copy_within(whole..have, 0);
                have -= whole;
            }
        });
        let started = Instant::now();
        {
            let mut s = shared.lock().unwrap();
            s.live = Some(Live { video, game: game.as_ref().ok().map(|g| g.1.clone()), mic: mic.as_ref().ok().and_then(|m| m.as_ref()).map(|m| m.1.clone()), fps: cfg.replay_fps });
            s.status = note;
        }
        // A game switching to exclusive fullscreen ends the capture; start again.
        while !stop.load(Ordering::Relaxed) && !broken.load(Ordering::Relaxed) && matches!(child.0.try_wait(), Ok(None)) { std::thread::sleep(Duration::from_millis(200)); }
        drop(child);
        let _ = reader.join();
        if stop.load(Ordering::Relaxed) { break; }
        fails = if started.elapsed().as_secs() < 5 { fails + 1 } else { 0 };
        if fails >= 8 {
            shared.lock().unwrap().live = None;
            // The GPU or driver may have changed: look for an encoder again next time.
            let _ = fs::remove_file(config::data_dir().join("encoder.json"));
            return set("Recording keeps stopping. Turn replay off and on to retry");
        }
        std::thread::sleep(Duration::from_millis(700));
    }
    shared.lock().unwrap().live = None;
}

/// One JPEG of the screen, held in memory only.
pub fn screenshot() -> Option<Vec<u8>> { picture(1280, 4) }
/// `width` in pixels. A lower `q` is a finer picture.
pub fn picture(width: u32, q: u32) -> Option<Vec<u8>> {
    let adapter = config::load::<Encoder>("encoder.json").map_or(0, |e| e.adapter);
    let o = win::quiet(tool("ffmpeg.exe")?).args(["-hide_banner", "-loglevel", "error", "-init_hw_device", &format!("d3d11va=dx:{adapter}"), "-filter_hw_device", "dx",
        "-f", "lavfi", "-i", &format!("ddagrab=framerate=30,hwdownload,format=bgra,scale='min({width},iw)':-2,format=yuvj420p"), "-frames:v", "1", "-c:v", "mjpeg", "-q:v", &q.to_string(), "-f", "image2pipe", "pipe:1"])
        .stdin(Stdio::null()).output().ok()?;
    (o.status.success() && o.stdout.starts_with(&[0xff, 0xd8])).then_some(o.stdout)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Clip { pub path: String, pub game: String, pub when: String, pub mb: f32 }
pub fn clips(dir: &str) -> Vec<Clip> {
    let mut v = vec![];
    for g in fs::read_dir(dir).into_iter().flatten().flatten() {
        for c in fs::read_dir(g.path()).into_iter().flatten().flatten() {
            if let Ok(m) = fs::metadata(c.path().join("clip.mp4")) {
                v.push(Clip { path: c.path().to_string_lossy().into(), game: g.file_name().to_string_lossy().into(), when: c.file_name().to_string_lossy().into(), mb: m.len() as f32 / 1_048_576.0 });
            }
        }
    }
    v.sort_by(|a, b| b.when.cmp(&a.when));
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    fn packet(t: u64, key: bool) -> Vec<u8> {
        let mut p = vec![0u8; TS];
        p[..6].copy_from_slice(&[0x47, 0x41, 0x00, 0x30, 1, if key { 0x40 } else { 0 }]);
        p[6..20].copy_from_slice(&[0, 0, 1, 0xe0, 0, 0, 0x80, 0x80, 5, 0x21 | ((t >> 29) & 0xe) as u8, (t >> 22) as u8, ((t >> 14) & 0xfe) as u8 | 1, (t >> 7) as u8, ((t << 1) & 0xfe) as u8 | 1]);
        p
    }
    #[test]
    fn ring_keeps_the_window_and_starts_on_a_keyframe() {
        let (mut v, t0) = (Video::default(), Instant::now());
        for i in 0..600u64 { v.push(&packet(i * 9000, i % 10 == 0), t0 + Duration::from_millis(i * 100), Duration::from_secs(30)); }
        let (bytes, secs, _) = v.clip(10).unwrap();
        assert!((30.0..=31.1).contains(&secs), "{secs}");
        assert_eq!(bytes.len(), (secs * 10.0).round() as usize * TS);
        assert_eq!(bytes[5], 0x40);
    }
    #[test]
    fn audio_gap_becomes_silence_in_the_right_place() {
        let t0 = Instant::now();
        let mut a = Audio { rate: 1000, channels: 1, chunks: VecDeque::new(), keep: Duration::from_secs(60) };
        a.push(t0 + Duration::from_millis(1000), std::iter::repeat_n(0.5, 100));
        a.push(t0 + Duration::from_millis(2000), std::iter::repeat_n(0.5, 100));
        let c = a.cut(t0 + Duration::from_millis(2000), 2.0);
        assert_eq!(c.len(), 4000);
        assert!(c[950 * 2] > 0 && c[1500 * 2] == 0 && c[1950 * 2] > 0 && c[800 * 2] == 0);
    }
}
