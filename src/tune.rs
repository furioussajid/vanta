//! Picks graphics settings for a game from what was measured, and writes them to the game's own file.
//! Every value that can be written comes from a list the game is known to accept.
use crate::{config::{self, Aim}, library::Game, win};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, ops::Range, path::{Path, PathBuf}};

// ---- the settings file ----------------------------------------------------
#[derive(Clone, Copy, PartialEq, Debug)]
enum Coding { Utf8, Utf8Bom, Utf16 { bom: bool }, Bytes }

/// A settings file in memory. Only the values that are set change; everything else stays byte for byte.
#[derive(Clone, Debug)]
pub struct Doc { pub path: PathBuf, text: String, coding: Coding, xml: bool }

impl Doc {
    pub fn open(path: &Path) -> Option<Self> {
        let b = fs::read(path).ok().filter(|b| !b.is_empty() && b.len() < 4_000_000)?;
        let wide = |b: &[u8]| String::from_utf16(&b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).ok();
        let (text, coding) = if b.starts_with(&[0xff, 0xfe]) { (wide(&b[2..])?, Coding::Utf16 { bom: true }) }
            else if b.len() > 3 && b[1] == 0 && b[3] == 0 { (wide(&b)?, Coding::Utf16 { bom: false }) }
            else if b.starts_with(&[0xef, 0xbb, 0xbf]) { (String::from_utf8(b[3..].to_vec()).ok()?, Coding::Utf8Bom) }
            else { match String::from_utf8(b) { Ok(t) => (t, Coding::Utf8), Err(e) => (e.as_bytes().iter().map(|&c| c as char).collect(), Coding::Bytes) } };
        Some(Self { path: path.into(), xml: text.trim_start().starts_with('<'), text, coding })
    }
    fn bytes(&self) -> Vec<u8> {
        let wide = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        match self.coding {
            Coding::Utf8 => self.text.clone().into_bytes(),
            Coding::Utf8Bom => [&[0xef, 0xbb, 0xbf], self.text.as_bytes()].concat(),
            Coding::Utf16 { bom } => [if bom { vec![0xff, 0xfe] } else { vec![] }, wide(&self.text)].concat(),
            Coding::Bytes => self.text.chars().map(|c| c as u8).collect(),
        }
    }
    /// Replaces the file in one step, so a crash cannot leave half of it behind.
    pub fn save(&self) -> io::Result<()> {
        if fs::metadata(&self.path)?.permissions().readonly() { return Err(io::Error::other("the settings file is read-only")); }
        let tmp = self.path.with_extension("vanta-tmp");
        fs::write(&tmp, self.bytes())?;
        put(&tmp, &self.path).inspect_err(|_| { let _ = fs::remove_file(&tmp); })
    }

    fn find(&self, group: &str, key: &str) -> Option<Range<usize>> {
        if let Some(a) = group.strip_prefix('@') { self.find_named(a, key) } else if self.xml { self.find_xml(group, key) } else { self.find_ini(group, key) }
    }
    /// Finds attribute `attr` of the one element with `Name="name"`, or of the `<name` element itself.
    fn find_named(&self, attr: &str, name: &str) -> Option<Range<usize>> {
        let mark = if name.starts_with('<') { format!("{name} ") } else { format!(" Name=\"{name}\"") };
        let i = self.text.find(&mark)?;
        // Two of them would leave it open which one counts.
        if self.text[i + mark.len()..].contains(&mark) { return None; }
        let from = self.text[..=i].rfind('<')?;
        let tag = &self.text[from..from + self.text[from..].find('>')?];
        let a = from + tag.find(&format!(" {attr}=\""))? + attr.len() + 3;
        Some(a..a + self.text[a..].find('"')?)
    }
    fn find_ini(&self, group: &str, key: &str) -> Option<Range<usize>> {
        let (mut at, mut inside) = (0, group.is_empty());
        for line in self.text.split_inclusive('\n') {
            let t = line.trim();
            if t.starts_with('[') && t.ends_with(']') { inside = &t[1..t.len() - 1] == group; }
            else if inside && let Some(eq) = line.find('=') && line[..eq].trim() == key {
                let v = &line[eq + 1..];
                let from = at + eq + 1 + (v.len() - v.trim_start().len()).min(v.trim_end_matches(['\r', '\n']).len());
                return Some(from..from + v.trim().len());
            }
            at += line.len();
        }
        None
    }
    /// Every key and value directly inside a group, as the file has them.
    fn pairs(&self, group: &str) -> Vec<(String, String)> {
        if !self.xml {
            let mut inside = false;
            return self.text.lines().filter_map(|l| {
                let t = l.trim();
                if t.starts_with('[') && t.ends_with(']') { inside = &t[1..t.len() - 1] == group; return None; }
                t.split_once('=').filter(|_| inside).map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            }).collect();
        }
        let Some(area) = self.text.split_once(&format!("<{group}>")).and_then(|x| x.1.split_once(&format!("</{group}>"))).map(|x| x.0) else { return vec![] };
        area.split('<').filter_map(|t| t.split(|c: char| c.is_whitespace() || ">/".contains(c)).next().filter(|k| !k.is_empty())).filter_map(|k| Some((k.to_string(), self.get(group, k)?.to_string()))).collect()
    }
    /// Finds `<key value="x" />` or `<key>x</key>` directly inside `<group>`.
    fn find_xml(&self, group: &str, key: &str) -> Option<Range<usize>> {
        let start = self.text.find(&format!("<{group}>"))? + group.len() + 2;
        let end = start + self.text[start..].find(&format!("</{group}>"))?;
        let area = &self.text[start..end];
        let mut from = 0;
        while let Some(i) = area[from..].find(&format!("<{key}")) {
            let i = from + i + 1 + key.len();
            from = i;
            let rest = &area[i..];
            if let Some(r) = rest.strip_prefix('>') { let n = r.find(&format!("</{key}>"))?; return Some(start + i + 1..start + i + 1 + n); }
            if rest.starts_with(char::is_whitespace) {
                let tag = &rest[..rest.find('>')?];
                let a = tag.find("value=\"")? + 7;
                return Some(start + i + a..start + i + a + tag[a..].find('"')?);
            }
        }
        None
    }
    pub fn get(&self, group: &str, key: &str) -> Option<&str> { self.find(group, key).map(|r| &self.text[r]) }
    pub fn set(&mut self, group: &str, key: &str, v: &str) -> bool {
        // A value can never break out of its place.
        if v.contains(['\n', '\r', '<', '>', '"', '&']) { return false; }
        match self.find(group, key) { Some(r) => { self.text.replace_range(r, v); true } None => self.insert(group, key, v) }
    }
    /// Crimson Desert leaves out every quality level that equals its default, so a missing one is added.
    /// The preset that counts for every quality level without a line of its own: "Ultra", or "Default".
    /// The game names it for the whole file, or, once there was a mix of values, only for the graphics part.
    fn preset(&self) -> Option<&str> {
        let named = |open: &str, end: &str| {
            let i = self.text.find(open)?;
            let tag = &self.text[i..i + self.text[i..].find('>')?];
            tag.split_once("::")?.1.split_once(end).map(|x| x.0)
        };
        named("<EngineOptionGraphics ", ".engineoptiongraphics\"").or_else(|| named("<EngineOption ", ".engineoption\""))
    }
    /// A graphics part that only names its preset gets room for lines. The game itself writes single values under
    /// a named preset this way.
    fn open_graphics(&mut self) {
        let Some(i) = self.text.find("<EngineOptionGraphics ") else { return };
        let Some(end) = self.text[i..].find('>').map(|n| i + n).filter(|&e| self.text[..e].ends_with('/')) else { return };
        let nl = if self.text.contains("\r\n") { "\r\n" } else { "\n" };
        self.text.replace_range(end - 1..=end, &format!(">{nl}\t\t</EngineOptionGraphics>"));
    }
    /// With a preset such as Ultra the game leaves out all quality levels. This writes them out one by one,
    /// in the form the game itself uses for its own mix of values, so that each can be changed.
    fn spell_out(&mut self, keys: &[(String, String)]) -> bool {
        const END: &str = "</EngineOptionResolution>";
        if self.text.contains("<EngineOptionGraphics ") { return false; }
        let Some(level) = self.preset().map(String::from) else { return false };
        let named = NAMED.contains(&level.as_str());
        if !named && level != "Default" || self.text.matches(END).count() != 1 { return false; }
        let nl = if self.text.contains("\r\n") { "\r\n" } else { "\n" };
        let mut s = format!("{nl}\t\t<EngineOptionGraphics Name=\"_graphicsOption\" Template=\"/OS_M_Windows::Default.engineoptiongraphics\">");
        if named { for (group, key) in keys { s += &format!("{nl}\t\t\t{}", line(group, key, &level)); } }
        s += &format!("{nl}\t\t</EngineOptionGraphics>");
        let at = self.text.find(END).unwrap() + END.len();
        self.text.insert_str(at, &s);
        if named { self.text = self.text.replacen(&format!("::{level}.engineoption\""), "::Default.engineoption\"", 1); }
        true
    }
    /// Takes a line out again that was not there before.
    fn drop_line(&mut self, key: &str) -> bool {
        let Some(i) = self.text.find(&format!(" Name=\"{key}\"")).filter(|_| optional(key)) else { return false };
        let from = self.text[..i].rfind('\n').unwrap_or(i);
        let Some(end) = self.text[i..].find("/>").map(|n| i + n + 2).filter(|&e| !self.text[i..e].contains('\n')) else { return false };
        self.text.replace_range(from..end, "");
        true
    }
    fn insert(&mut self, group: &str, key: &str, v: &str) -> bool {
        if key == RECONSTRUCTION {
            // Left out by the game while it is off.
            const VIDEO: &str = "<EngineOptionVideo Name=\"_videoOption\">";
            let Some(i) = self.text.find(VIDEO).filter(|_| group == "@_value") else { return false };
            self.text.insert_str(i + VIDEO.len(), &format!("\n\t\t\t<OptionBool Name=\"{key}\" _value=\"{v}\"/>"));
            return true;
        }
        self.open_graphics();
        let Some(attr) = group.strip_prefix('@').filter(|_| optional(key) && !self.text.contains(&format!("Name=\"{key}\""))) else { return false };
        let Some(i) = self.text.find("<EngineOptionGraphics ") else { return false };
        let Some(end) = self.text[i..].find('>').map(|n| i + n).filter(|&e| !self.text[..e].ends_with('/')) else { return false };
        debug_assert!(!attr.is_empty());
        self.text.insert_str(end + 1, &format!("\n\t\t\t{}", line(group, key, v)));
        true
    }
}

/// Lines the game leaves out while they stand at its default. Those may be added and taken out again.
fn optional(key: &str) -> bool { key.ends_with("LevelSelect") || is_switch(key) }
fn is_switch(key: &str) -> bool { key.starts_with("_enable") && key != RECONSTRUCTION }

// ---- what can be changed --------------------------------------------------
/// Share of a frame's time one step costs, for the graphics card and the processor, and how much
/// one step matters to the eye. These are starting estimates: the second measurement corrects them.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind { Upscale, Rays, Light, Shadows, Reflections, Fog, Occlusion, Effects, Post, Textures, Distance, Plants, Water, People, Shading, Surface, Hair, Smoothing, Model }
impl Kind {
    fn cost(self) -> (f32, f32, f32) {
        match self {
            Self::Upscale => (0.17, 0.0, 1.9), Self::Rays => (0.22, 0.08, 1.7), Self::Light => (0.10, 0.02, 1.6), Self::Shadows => (0.06, 0.03, 0.9),
            Self::Reflections => (0.05, 0.0, 0.8), Self::Fog => (0.05, 0.0, 0.5), Self::Occlusion => (0.03, 0.0, 0.5), Self::Effects => (0.03, 0.01, 0.5),
            Self::Post => (0.03, 0.0, 0.5), Self::Textures => (0.01, 0.0, 1.6), Self::Distance => (0.03, 0.07, 1.1), Self::Plants => (0.05, 0.03, 0.8),
            Self::Water => (0.02, 0.0, 0.4), Self::People => (0.01, 0.08, 0.7), Self::Shading => (0.03, 0.0, 0.7), Self::Surface => (0.03, 0.0, 0.5),
            Self::Hair => (0.12, 0.0, 0.6), Self::Smoothing => (0.03, 0.0, 0.9), Self::Model => (0.18, 0.0, 0.3),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Step { pub label: String, pub set: Vec<(String, String, String)> }
/// One setting with every value it may get, lowest first.
#[derive(Clone, PartialEq, Debug)]
pub struct Ladder { pub id: String, pub name: String, pub kind: Kind, pub steps: Vec<Step>, pub at: usize, floor: usize,
    /// Share of a frame's time saved by going down from each step, where it was measured for this game.
    cost: Vec<f32>,
    /// Which of these were measured on this PC. They need no correction.
    real: Vec<bool>,
    /// The file says where it stands. Otherwise the game uses its default, which only its menu shows.
    pub sure: bool,
    /// Page and label in the game's own menu, where they are known.
    menu: &'static str }

fn same(a: &str, b: &str) -> bool { a.eq_ignore_ascii_case(b) || matches!((a.parse::<f64>(), b.parse::<f64>()), (Ok(x), Ok(y)) if (x - y).abs() < 1e-4) }

impl Ladder {
    /// Works out where the setting stands now. A value of the user's own that is on no list is left alone.
    fn new(doc: &Doc, id: &str, name: &str, kind: Kind, floor: usize, mut steps: Vec<Step>) -> Option<Self> {
        for s in &mut steps { s.set.retain(|(g, k, _)| doc.get(g, k).is_some()); }
        let at = steps.iter().rposition(|s| !s.set.is_empty() && s.set.iter().all(|(g, k, v)| doc.get(g, k).is_some_and(|x| same(x, v))))?;
        (steps.len() > 1).then(|| Self { id: id.into(), name: name.into(), kind, floor: floor.min(at), steps, at, cost: vec![], real: vec![], sure: true, menu: "" })
    }
    #[cfg(test)]
    pub fn sample(id: &str, name: &str, kind: Kind, steps: Vec<Step>, at: usize) -> Self { Self { id: id.into(), name: name.into(), kind, steps, at, floor: 0, cost: vec![], real: vec![], sure: true, menu: "" } }
    /// What going down from step `i` saves.
    fn share(&self, i: usize, cpu: bool) -> f32 { let c = self.kind.cost(); if cpu { c.1 } else { self.cost.get(i).copied().unwrap_or(c.0) } }
    /// The same, corrected with what this PC has shown.
    fn saves(&self, i: usize, cpu: bool, scale: f32) -> f32 {
        if !cpu && self.real.get(i) == Some(&true) { self.cost[i] } else { (self.share(i, cpu) * scale).min(0.6) }
    }
    pub fn lowest(&self) -> usize { self.floor }
    /// Where the game's menu has it.
    pub fn place(&self) -> String { if self.menu.is_empty() { self.name.clone() } else { self.menu.into() } }
    /// How much it is likely to matter for speed.
    pub fn weight(&self) -> f32 { let known: f32 = self.cost.iter().copied().fold(0.0, f32::max); self.kind.cost().0 * 0.5 + if self.cost.is_empty() { self.kind.cost().0 } else { known } }
    /// The measured steps, by label.
    pub fn known_costs(&self) -> Vec<(&str, f32)> { self.steps.iter().enumerate().filter(|(i, _)| self.real.get(*i) == Some(&true)).map(|(i, s)| (s.label.as_str(), self.cost[i])).collect() }
    pub fn measured(&self) -> bool { self.real.contains(&true) }
    /// How much of a frame's time lies between two places, spread over the steps in between.
    pub fn split(&self, low: usize, high: usize, share: f32) -> Vec<(String, f32)> {
        let all: f32 = (low + 1..=high).map(|i| self.share(i, false)).sum();
        (low + 1..=high).map(|i| { let part = if all > 0.0 { self.share(i, false) / all } else { 1.0 / (high - low) as f32 }; (self.steps[i].label.clone(), 1.0 - (1.0 - share).powf(part)) }).collect()
    }
    /// Takes over what was measured, given as the label of the upper step and the share it costs.
    pub fn learn(&mut self, m: &[(String, f32)]) {
        let mut cost: Vec<f32> = (0..self.steps.len()).map(|i| self.share(i, false)).collect();
        let mut real = vec![false; cost.len()];
        for (i, s) in self.steps.iter().enumerate().skip(1) { if let Some(x) = m.iter().find(|x| x.0 == s.label) { (cost[i], real[i]) = (x.1.clamp(0.0, 0.8), true); } }
        // A step above one that is known to be heavy is hardly cheaper than that one.
        for i in 2..cost.len() { if !real[i] && real[i - 1] { cost[i] = cost[i].max(cost[i - 1]); } }
        if real.contains(&true) { (self.cost, self.real) = (cost, real); }
    }
}

fn step(label: &str, set: &[(&str, &str, &str)]) -> Step { Step { label: label.into(), set: set.iter().map(|(g, k, v)| (g.to_string(), k.to_string(), v.to_string())).collect() } }

/// A frame rate limit written in the file, and the values it may get. "0" means no limit.
#[derive(Clone, PartialEq, Debug)]
pub struct Limiter { group: String, key: String, values: Vec<u32> }

#[derive(Clone, Debug)]
pub struct Profile {
    pub title: &'static str, pub doc: Doc, pub ladders: Vec<Ladder>, limiter: Option<Limiter>,
    /// The game never runs faster than this.
    pub cap: Option<f32>,
    /// Written along with any change, such as "the preset is custom".
    also: Vec<(String, String, String)>,
    /// Changing its file while it is closed is fine, even though its online part has anti-cheat.
    pub safe: bool,
    /// The game has DLSS or FSR in its menu, but the file does not say it in a known way.
    pub menu_upscaler: bool,
}

const LEVELS: [&str; 4] = ["Low", "Medium", "High", "Ultra"];

fn red_dead(doc: Doc) -> Profile {
    use Kind::*;
    let mut l = vec![];
    for (g, k, name, kind, floor) in [("graphics", "textureQuality", "Textures", Textures, 1), ("graphics", "lightingQuality", "Lighting", Light, 1), ("graphics", "ambientLightingQuality", "Ambient lighting", Occlusion, 1),
        ("graphics", "shadowQuality", "Shadows", Shadows, 0), ("graphics", "farShadowQuality", "Far shadows", Shadows, 1), ("graphics", "reflectionQuality", "Reflections", Reflections, 0), ("graphics", "mirrorQuality", "Mirrors", Water, 1),
        ("graphics", "ssao", "Ambient occlusion", Occlusion, 1), ("graphics", "volumetricsQuality", "Fog and light beams", Fog, 0), ("graphics", "particleQuality", "Particles", Effects, 1), ("graphics", "tessellation", "Surface detail", Surface, 1),
        ("graphics", "waterQuality", "Water", Fog, 1), ("advancedGraphics", "volumetricsRaymarchQuality", "Fog detail", Fog, 1), ("advancedGraphics", "volumetricsLightingQuality", "Fog lighting", Fog, 1),
        ("advancedGraphics", "waterReflectionQuality", "Water reflections", Reflections, 1), ("advancedGraphics", "waterRefractionQuality", "Water refraction", Water, 1), ("advancedGraphics", "treeQuality", "Trees", Plants, 1), ("advancedGraphics", "shadowGrassShadows", "Grass shadows", Shadows, 0)] {
        l.extend(Ladder::new(&doc, k, name, kind, floor, LEVELS.iter().map(|v| step(v, &[(g, k, &format!("kSettingLevel_{v}"))])).collect()));
    }
    l.extend(switch_off(&doc, "reflectionMSAA", "Reflection smoothing", Post, &[("advancedGraphics", "reflectionMSAA", "0")]));
    Profile { title: "Red Dead Redemption 2", ladders: l, limiter: None, cap: None, also: vec![], safe: true, menu_upscaler: doc.get("graphics", "dlssQuality").is_some(), doc }
}

/// A setting that may be turned off, and back to what it was, but is never turned on.
fn switch_off(doc: &Doc, id: &str, name: &str, kind: Kind, off: &[(&str, &str, &str)]) -> Option<Ladder> {
    let now: Vec<_> = off.iter().filter_map(|(g, k, v)| Some((*g, *k, *v, doc.get(g, k)?))).collect();
    let is_off = |v: &str| same(v, "0") || same(v, "false");
    if now.first().is_none_or(|n| is_off(n.3)) { return None; }
    let on: Vec<_> = now.iter().map(|n| (n.0, n.1, n.3)).collect();
    Ladder::new(doc, id, name, kind, 0, vec![step("Off", off), step("On", &on)])
}

fn gta(doc: Doc) -> Profile {
    use Kind::*;
    let new = doc.get("graphics", "RTReflection_Enabled").is_some();
    let mut l = vec![];
    // The highest value of each is what the game's own top choice writes. 0 is the lowest everywhere.
    for (k, name, kind, top, floor, twin) in [("TextureQuality", "Textures", Textures, 2, 1, ""), ("ShadowQuality", "Shadows", Shadows, 3, 1, ""), ("ReflectionQuality", "Reflections", Reflections, 3, 0, "ReflectionQuality"), ("GrassQuality", "Grass", Plants, 3, 0, ""),
        ("ShaderQuality", "Shaders", Shading, 2, 0, ""), ("ParticleQuality", "Particles", Effects, if new { 3 } else { 2 }, 0, ""), ("WaterQuality", "Water", Water, if new { 3 } else { 2 }, 0, ""), ("PostFX", "Post effects", Post, 3, 0, "PostFXQuality")] {
        let names: &[&str] = if top == 3 { &["Normal", "High", "Very high", "Ultra"] } else { &["Normal", "High", "Very high"] };
        l.extend(Ladder::new(&doc, k, name, kind, floor, names.iter().enumerate().map(|(i, n)| {
            let v = i.to_string();
            let mut set = vec![("graphics", k, v.as_str())];
            if !twin.is_empty() { set.push(("Presets", twin, v.as_str())); }
            step(n, &set)
        }).collect()));
    }
    for (id, name, kind, off) in [("RTGI", "Ray traced global light", Light, &[("graphics", "RTIndirectDiffuse_Enabled", "false"), ("graphics", "RTIndirectDiffuse_SecondBounce_Enabled", "false"), ("Presets", "RTGIQuality", "0")][..]), ("RTReflection", "Ray traced reflections", Rays, &[("graphics", "RTReflection_Enabled", "false"), ("Presets", "RTReflectionQuality", "0")]),
        ("RTShadows", "Ray traced shadows", Rays, &[("graphics", "RTShadows_Enabled", "false"), ("Presets", "RTShadowQuality", "0")]), ("RTAO", "Ray traced ambient occlusion", Rays, &[("graphics", "RTAmbientOcclusion_Enabled", "false"), ("Presets", "RTAOQuality", "0")]),
        ("MSAA", "MSAA", Rays, &[("graphics", "MSAA", "0")]), ("ReflectionMSAA", "Reflection MSAA", Post, &[("graphics", "ReflectionMSAA", "0")])] {
        l.extend(switch_off(&doc, id, name, kind, off));
    }
    Profile { title: "Grand Theft Auto V", ladders: l, limiter: None, cap: None, also: vec![], safe: true, menu_upscaler: new, doc }
}

fn sekiro(doc: Doc) -> Profile {
    use Kind::*;
    let mut l = vec![];
    for (k, name, kind, floor, top) in [("TextureQuality", "Textures", Textures, 1, 4), ("SSAO", "Ambient occlusion", Occlusion, 1, 4), ("DepthOfField", "Depth of field", Post, 1, 4), ("ShadowQuality", "Shadows", Shadows, 0, 4), ("LightingQuality", "Lighting", Light, 1, 4),
        ("EffectsQuality", "Effects", Effects, 1, 4), ("ReflectionQuality", "Reflections", Reflections, 0, 4), ("VolumetricEffectQuality", "Fog and light beams", Fog, 0, 4), ("WaterSurfaceQuality", "Water", Water, 0, 3), ("ShadeQuality", "Shaders", Shading, 1, 3), ("LodQuality", "Distance detail", Distance, 1, 3)] {
        l.extend(Ladder::new(&doc, k, name, kind, floor, [("Low", "LOW"), ("Medium", "MEDIUM"), ("High", "HIGH"), ("Max", "MAX")][..top].iter().map(|(n, v)| step(n, &[("config", k, v)])).collect()));
    }
    let also = [("QualitySetting", "CUSTOM"), ("Auto-detectBestRenderingSettings", "OFF")].map(|(k, v)| ("config".to_string(), k.to_string(), v.to_string())).into();
    Profile { title: "Sekiro", ladders: l, limiter: None, cap: Some(60.0), also, safe: true, menu_upscaler: false, doc }
}

/// The Witcher 3 comes with a list of its own menu choices and what each one writes.
fn witcher(doc: Doc, exe: &Path, dlss: bool) -> Option<Profile> {
    use Kind::*;
    let bin = exe.ancestors().find(|p| p.join(r"config\r4game\user_config_matrix\pc").is_dir())?;
    let new = exe.to_string_lossy().to_lowercase().contains("x64_dx12");
    let dir = bin.join(r"config\r4game\user_config_matrix\pc");
    let menu = [if new { "graphics.xml" } else { "graphicsdx11.xml" }, "graphics.xml", "rendering.xml"].iter().find_map(|f| Doc::open(&dir.join(f)))?.text;
    let mut l = vec![];
    for (id, name, kind, floor) in [("Virtual_TexturesOptionVar", "Textures", Textures, 2), ("Virtual_ShadowsOptionVar", "Shadows", Shadows, 1), ("Virtual_FoliageVisibility", "Foliage distance", Plants, 1), ("Virtual_GrassOptionVar", "Grass", Plants, 1), ("Virtual_WaterOptionVar", "Water", Water, 0),
        ("Virtual_TerrainOptionVar", "Terrain", Surface, 1), ("Virtual_LevelOfDetailOptionVar", "Detail distance", Distance, 1), ("Virtual_CommunitySpawnLimit", "Background characters", People, 1), ("SSAOEnabled", "Ambient occlusion", Occlusion, 1), ("Virtual_SSREnabled", "Screen reflections", Reflections, 0)] {
        l.extend(Ladder::new(&doc, id, name, kind, floor, menu_steps(&menu, id)));
    }
    for (id, name, kind, g, k, v) in [("RT", "Ray tracing", Light, "Rendering/RT", "EnableRT", "false"), ("RTReflections", "Ray traced reflections", Rays, "Rendering/RT", "EnableRtRadiance", "false"), ("RTShadows", "Ray traced shadows", Rays, "Rendering/RT", "Shadows", "false"),
        ("RTAO", "Ray traced ambient occlusion", Rays, "Rendering/RT", "RTAOEnabled", "false"), ("HairWorks", "HairWorks", Hair, "Rendering", "HairWorksLevel", "0")] {
        if !new && g == "Rendering/RT" { continue; }
        l.extend(switch_off(&doc, id, name, kind, &[(g, k, v)]));
    }
    // The upscaler in use, or the one this card can use, from fastest to sharpest.
    if new {
        let mode = doc.get("PostProcess", "AAMode").unwrap_or_default().to_string();
        let (tag, m, key, q): (_, _, _, &[(&str, &str)]) = match mode.as_str() {
            "7" => ("XeSS", "7", "XESSQuality", &[("performance", "4"), ("balanced", "3"), ("quality", "2"), ("ultra quality", "1")]),
            "6" => ("DLSS", "6", "DLSSQuality", &[("performance", "3"), ("balanced", "2"), ("quality", "1")]),
            "5" => ("FSR", "5", "FSR2Quality", &[("performance", "3"), ("balanced", "2"), ("quality", "1")]),
            _ if dlss => ("DLSS", "6", "DLSSQuality", &[("performance", "3"), ("balanced", "2"), ("quality", "1")]),
            _ => ("FSR", "5", "FSR2Quality", &[("performance", "3"), ("balanced", "2"), ("quality", "1")]),
        };
        let mut s: Vec<Step> = q.iter().map(|(n, v)| step(&format!("{tag} {n}"), &[("PostProcess", "AAMode", m), ("PostProcess", key, v)])).collect();
        if mode != m { s.push(step("Off", &[("PostProcess", "AAMode", &mode)])); }
        if doc.get("PostProcess", key).is_some() { l.extend(Ladder::new(&doc, "Upscaling", "Upscaling", Upscale, 0, s)); }
    }
    let limiter = doc.get("Engine", "LimitFPS").map(|_| Limiter { group: "Engine".into(), key: "LimitFPS".into(), values: if new { vec![60, 75, 90, 120, 144, 0] } else { vec![60, 0] } });
    Some(Profile { title: "The Witcher 3", ladders: l, limiter, cap: None, also: vec![], safe: true, menu_upscaler: false, doc })
}

/// Choices of one menu entry, lowest first, as the game lists them.
fn menu_steps(xml: &str, id: &str) -> Vec<Step> {
    let attr = |s: &str, k: &str| -> Option<String> { let a = s.find(&format!("{k}=\""))? + k.len() + 2; Some(s[a..a + s[a..].find('"')?].to_string()) };
    // The entry itself starts with <Var. Presets above it only mention its name.
    let Some(from) = xml.match_indices("<Var ").map(|m| m.0).find(|&i| xml[i..].split('>').next().and_then(|t| attr(t, " id")).is_some_and(|x| x == id)) else { return vec![] };
    let area = &xml[from..from + xml[from..].find("</Var>").unwrap_or(0)];
    area.split("<Option ").skip(1).map(|o| {
        let label = match attr(o, "displayName").unwrap_or_default().as_str() { "uber" => "Ultra".into(), "panel_mainmenu_option_value_off" => "Off".into(), n => { let mut c = n.chars(); c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str()) } };
        Step { label, set: o.split("<Entry ").skip(1).filter_map(|e| { let e = e.split('>').next()?; Some((attr(e, "overrideGroup")?, attr(e, "varId")?, attr(e, "value")?)) }).collect() }
    }).collect()
}

/// Unreal Engine games keep the same groups of settings, each from 0 to 3.
fn unreal(doc: Doc) -> Option<Profile> {
    use Kind::*;
    let g = "ScalabilityGroups";
    // Some studios add their own ending to the names.
    let key = |k: &str| doc.text.lines().filter_map(|l| l.split_once('=')).map(|x| x.0.trim()).find(|x| *x == k || x.strip_prefix(k).is_some_and(|r| r.starts_with('_'))).map(String::from);
    let mut l = vec![];
    for (k, name, kind, floor) in [("sg.TextureQuality", "Textures", Textures, 1), ("sg.GlobalIlluminationQuality", "Global light", Light, 1), ("sg.ShadowQuality", "Shadows", Shadows, 1), ("sg.ReflectionQuality", "Reflections", Reflections, 1), ("sg.EffectsQuality", "Effects", Effects, 1),
        ("sg.PostProcessQuality", "Post effects", Post, 1), ("sg.AntiAliasingQuality", "Anti-aliasing", Smoothing, 1), ("sg.FoliageQuality", "Plants", Plants, 1), ("sg.ShadingQuality", "Shaders", Shading, 1), ("sg.ViewDistanceQuality", "View distance", Distance, 1)] {
        let Some(k) = key(k) else { continue };
        // Level 4 is made for films. It is offered only where it is already in use, as a way down.
        let film = doc.get(g, &k) == Some("4");
        l.extend(Ladder::new(&doc, &k, name, kind, floor, ["Low", "Medium", "High", "Epic", "Cinematic"].iter().take(if film { 5 } else { 4 }).enumerate().map(|(i, n)| step(n, &[(g, &k, &i.to_string())])).collect()));
    }
    if l.is_empty() { return None; }
    // 0 means the game decides, and other odd numbers belong to its own menu.
    if let Some(k) = key("sg.ResolutionQuality") && let Some(now) = doc.get(g, &k).and_then(|v| v.parse::<f32>().ok()).filter(|v| (50.0..=100.0).contains(v)) {
        let mut v = vec![50.0, 58.0, 67.0, 77.0, 100.0];
        if !v.contains(&now) { v.push(now); v.sort_by(f32::total_cmp); }
        l.extend(Ladder::new(&doc, &k, "Render resolution", Upscale, 0, v.iter().map(|v| step(&format!("{v:.0}%"), &[(g, &k, &v.to_string())])).collect()));
    }
    let section = doc.text.lines().scan(String::new(), |s, l| { let t = l.trim(); if t.starts_with('[') && t.ends_with(']') { *s = t[1..t.len() - 1].into(); } Some((s.clone(), t.starts_with("FrameRateLimit="))) }).find(|x| x.1).map(|x| x.0);
    let limiter = section.map(|s| Limiter { group: s, key: "FrameRateLimit".into(), values: vec![0] });
    Some(Profile { title: "Unreal Engine", ladders: l, limiter, cap: None, also: vec![], safe: false, menu_upscaler: true, doc })
}

pub const RECONSTRUCTION: &str = "_enableRayReconstruction";

/// Crimson Desert writes every quality level by name. The names are the ones in its own program file.
/// The costs were measured one by one on an RTX 3060, outdoors: few settings but shadows, ray tracing and upscaling matter.
/// The two highest lighting levels follow Hardware Unboxed's test.
/// `old` is an RTX 20 or 30 card, on which DLSS 4.5 takes far more time than 4.0.
const NAMED: [&str; 7] = ["Minimum", "Low", "Medium", "High", "Ultra", "Cinematic", "Maximum"];
fn line(group: &str, key: &str, v: &str) -> String { let attr = group.trim_start_matches('@'); format!("<{} Name=\"{key}\" {attr}=\"{v}\"/>", if attr == "_value" { if is_switch(key) { "OptionBool" } else { "OptionStringVector" } } else { "EnumSelectQualityLevel" }) }

fn crimson(doc: Doc, old: bool) -> Profile {
    use Kind::*;
    let mut l = vec![];
    let names = NAMED;
    // With a preset, everything the file does not name stands at that preset.
    let preset = doc.preset().and_then(|p| names.iter().position(|n| *n == p));
    for (k, a, name, kind) in [("_textureQualityLevelSelect", "@_select", "Textures", Textures), ("_lightingQualityLevelSelect", "@_select", "Lighting", Light), ("_shadowQualityLevelSelect", "@_select", "Shadows", Shadows),
        ("_reflectionQualityLevelSelect", "@_select", "Reflections", Reflections), ("_volumetricFogQualityLevelSelect", "@_select", "Volumetric fog", Fog), ("_foliageDensityLevelSelect", "@_select", "Foliage", Plants), ("_modelQualityLevelSelect", "@_select", "Models", Distance),
        ("_waterQualityLevelSelect", "@_select", "Water", Water), ("_effectQualityLevelSelect", "@_select", "Effects", Effects), ("_simulationQualityLevelSelect", "@_select", "Simulation", Effects), ("_postProcessingQualityLevelSelect", "@_value", "Post effects", Post)] {
        // The very top is offered only where it is already in use, as a way down.
        let top = if doc.get(a, k) == Some("Maximum") { 7 } else { 6 };
        let steps: Vec<Step> = names[..top].iter().map(|n| step(n, &[(a, k, n)])).collect();
        let new = Ladder::new(&doc, k, name, kind, 2, steps.clone()).or_else(|| doc.get(a, k).is_none().then(|| Ladder { id: k.into(), name: name.into(), kind, steps, at: preset.unwrap_or(3).min(top - 1), floor: 2.min(preset.unwrap_or(3)), cost: vec![], real: vec![], sure: preset.is_some(), menu: "" }));
        let (label, cost) = match name {
            "Textures" => ("Graphics > Texture Quality", [0.0; 7]), "Lighting" => ("Graphics > Lighting Quality", [0.0, 0.015, 0.015, 0.005, 0.006, 0.087, 0.36]), "Shadows" => ("Graphics > Shadow Quality", [0.0, 0.015, 0.015, 0.055, 0.02, 0.03, 0.03]),
            "Reflections" => ("Graphics > Reflection Quality", [0.003; 7]), "Volumetric fog" => ("Graphics > Volumetric Fog Quality", [0.0, 0.015, 0.015, 0.002, 0.002, 0.005, 0.02]), "Foliage" => ("Graphics > Foliage Density", [0.01; 7]), "Models" => ("Graphics > Model Quality", [0.0, 0.016, 0.016, 0.007, 0.007, 0.038, 0.04]),
            "Water" => ("Graphics > Water Quality", [0.003; 7]), "Effects" => ("Graphics > Effect Quality", [0.003; 7]), "Simulation" => ("Graphics > Simulation Quality", [0.003; 7]), _ => ("Graphics > Post-processing Effect Quality", [0.003; 7]),
        };
        l.extend(new.map(|x| Ladder { cost: cost.into(), menu: label, ..x }));
    }
    let listed = |v: &str| doc.text.contains(&format!("_mode=\"{v}\""));
    let sharp = [("Performance", "50%"), ("Balanced", "59%"), ("Quality", "67%"), ("Full resolution", "AA")];
    let up = Ladder::new(&doc, "_upscaleResolution", "Upscaling", Upscale, 0, sharp.iter().filter(|s| listed(s.1)).map(|(n, v)| step(n, &[("@_select", "_upscaleResolution", v)])).collect());
    let menu_upscaler = up.is_none();
    l.extend(up.map(|x| Ladder { cost: x.steps.iter().enumerate().map(|(i, s)| if i == 0 { 0.0 } else { match s.label.as_str() { "Balanced" => 0.06, "Quality" => 0.05, _ => 0.2 } }).collect(), menu: "Video > Upscale Resolution", ..x }));
    if old {
        let v = ["NVIDIA DLSS 4.0", "NVIDIA DLSS 4.5", "NVIDIA DLSS 4.5 L"];
        l.extend(Ladder::new(&doc, "_upscaleModeSelect", "DLSS version", Model, 0, v.iter().map(|v| step(v, &[("@_value", "_upscaleModeSelect", v)])).collect()).map(|x| Ladder { cost: vec![0.0, 0.15, 0.03], menu: "Video > Upscale Mode", ..x }));
    }
    // By far the heaviest choice. The game leaves its line out while it is off.
    let at = doc.get("@_value", RECONSTRUCTION).is_some_and(|v| !same(v, "False"));
    l.push(Ladder { id: RECONSTRUCTION.into(), name: "Ray Reconstruction".into(), kind: Rays, steps: vec![step("Off", &[("@_value", RECONSTRUCTION, "False")]), step("On", &[("@_value", RECONSTRUCTION, "True")])], at: at as usize, floor: 0, cost: vec![0.0; 2], real: vec![], sure: true,
        menu: "Video > Ray Reconstruction" });
    // Left out of the file while they are on, which is certain only for the higher presets.
    for (key, name, kind, cost, menu) in [("_enableRaytracing", "Raytracing", Rays, 0.045, "Graphics > Raytracing"), ("_enableSmallScaleAutoplacement", "Decorative mesh", Plants, 0.012, "Graphics > Detail Decorative Mesh")] {
        let now = doc.get("@_value", key);
        l.push(Ladder { id: key.into(), name: name.into(), kind, steps: vec![step("Off", &[("@_value", key, "False")]), step("On", &[("@_value", key, "True")])], at: !now.is_some_and(|v| same(v, "False")) as usize, floor: 0, cost: vec![0.0, cost], real: vec![], sure: now.is_some() || preset.is_some_and(|p| p >= 4), menu });
    }
    let also = vec![("@_selectPreset".into(), "<EngineOptionSave".into(), "Custom".into())];
    Profile { title: "Crimson Desert", ladders: l, limiter: None, cap: None, also, safe: true, menu_upscaler, doc }
}

/// The Documents folder, wherever the user or OneDrive moved it.
pub fn documents() -> PathBuf {
    win::reg_string(false, r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders", "Personal").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Documents"))
}
fn env(k: &str) -> PathBuf { PathBuf::from(std::env::var_os(k).unwrap_or_default()) }

/// The settings of the game that runs from `exe`, if its file is one of the known kinds.
pub fn profile(exe: &str, dlss: bool) -> Option<Profile> {
    let p = Path::new(exe);
    let name = p.file_name()?.to_string_lossy().to_lowercase();
    let docs = documents();
    let rock = docs.join("Rockstar Games");
    match name.as_str() {
        "rdr2.exe" => Doc::open(&rock.join(r"Red Dead Redemption 2\Settings\system.xml")).map(red_dead),
        "gta5_enhanced.exe" => Doc::open(&rock.join(r"GTAV Enhanced\settings.xml")).map(gta),
        "gta5.exe" => Doc::open(&rock.join(r"GTA V\settings.xml")).map(gta),
        "crimsondesert.exe" => Doc::open(&env("LOCALAPPDATA").join(r"Pearl Abyss\CD\save\user_engine_option_save.xml")).map(|d| crimson(d, { let c = crate::sensors::card().0; c.contains("RTX 20") || c.contains("RTX 30") })),
        "sekiro.exe" => Doc::open(&env("APPDATA").join(r"Sekiro\GraphicsConfig.xml")).map(sekiro),
        "witcher3.exe" => {
            let f = if exe.to_lowercase().contains("x64_dx12") { "dx12user.settings" } else { "user.settings" };
            witcher(Doc::open(&docs.join("The Witcher 3").join(f))?, p, dlss)
        }
        _ => {
            // <Project>\Binaries\Win64\Game.exe keeps its settings under the project's name.
            let bin = p.ancestors().find(|a| a.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Binaries")))?;
            let project = bin.parent()?.file_name()?.to_owned();
            let saved = env("LOCALAPPDATA").join(project).join(r"Saved\Config");
            // The newest one is the one in use: engine updates changed the folder's name.
            let file = fs::read_dir(saved).ok()?.flatten().map(|e| e.path().join("GameUserSettings.ini")).filter(|f| f.is_file()).max_by_key(|f| fs::metadata(f).and_then(|m| m.modified()).ok())?;
            unreal(Doc::open(&file)?)
        }
    }.filter(|p| !p.ladders.is_empty())
}

/// Protection found in the game's own folder, for games that are on no list.
pub fn protected(g: &Game) -> bool {
    fn look(d: &Path, deep: u32) -> bool {
        fs::read_dir(d).into_iter().flatten().flatten().any(|e| {
            let n = e.file_name().to_string_lossy().to_lowercase();
            ["easyanticheat", "battleye", "eaanticheat", "start_protected_game", "nprotect", "gameguard", "equ8", "vanguard"].iter().any(|k| n.starts_with(k))
                || deep > 0 && e.file_type().is_ok_and(|t| t.is_dir()) && !["content", "paks", "data", "movies"].contains(&n.as_str()) && look(&e.path(), deep - 1)
        })
    }
    let d = Path::new(&g.dir);
    let d = if d.is_file() { d.parent().unwrap_or(d) } else { d };
    g.anti_cheat || look(d, 3)
}

// ---- choosing -------------------------------------------------------------
/// What a minute of play looked like.
#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Shot { pub fps: f32, pub low1: f32, pub cpu: f32, pub core: f32, pub gpu: Option<f32>, pub vram: Option<f32>, pub vram_total: Option<f32>, /// FPS in the heaviest fifth of the way, 0 where it was not looked at.
    pub hard: f32, /// Hardly anything moved, so heavier places are still to come.
    pub still: bool }
impl Shot {
    /// The FPS that has to hold: the one of the heavy places, not the average.
    pub fn pace(&self) -> f32 { if self.hard > 0.0 { self.hard } else { self.fps } }
    /// The lowest FPS are far below even the heavy places: loading or the processor, which no graphics setting helps.
    pub fn hitches(&self) -> bool { self.hard > 0.0 && self.low1 > 0.0 && self.low1 < self.hard * 0.65 }
    /// The same play at another speed.
    pub fn times(self, f: f32) -> Self { Self { fps: self.fps * f, low1: self.low1 * f, hard: self.hard * f, ..self } }
}

/// The way through the game while it is measured, cut into short stretches.
#[derive(Clone, Default, Debug)]
pub struct Route { all: Vec<f32>, ms: f32, n: u32, usual: f32 }
impl Route {
    /// `long` is the length of a stretch in seconds.
    pub fn add(&mut self, ms: f32, long: f32) {
        // A long pause is loading, and a single hitch says nothing about the place. The 1% low counts those.
        if ms.is_nan() || !(0.05..250.0).contains(&ms) { return; }
        if self.usual > 0.0 && ms > (self.usual * 3.0).max(50.0) { return; }
        self.usual += (ms - self.usual) * if self.usual == 0.0 { 1.0 } else { 0.02 };
        self.ms += ms;
        self.n += 1;
        if self.ms >= long * 1000.0 { self.all.push(self.n as f32 * 1000.0 / self.ms); (self.ms, self.n) = (0.0, 0); }
    }
    /// The FPS of the heaviest fifth, and whether the scene hardly changed at all.
    pub fn judge(&self) -> (f32, bool) {
        let mut v = self.all.clone();
        if v.len() < 5 { return (0.0, false); }
        v.sort_by(f32::total_cmp);
        let n = (v.len() / 5).max(1);
        let hard = v[..n].iter().sum::<f32>() / n as f32;
        (hard, (v[v.len() - 1 - v.len() / 10] - v[v.len() / 10]) / (v.iter().sum::<f32>() / v.len() as f32) < 0.06)
    }
}

impl From<&crate::analysis::Report> for Shot {
    fn from(r: &crate::analysis::Report) -> Self { Self { fps: r.fps, low1: r.low1, cpu: r.cpu, core: r.core, gpu: r.gpu, vram: r.vram_max, vram_total: r.vram_total, ..Default::default() } }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Need { /// Frames must get this much cheaper for the graphics card. Below 1 there is room to spare.
    Card(f32), /// The processor is what is slow.
    Processor(f32), /// Fast enough, and nothing says how much more it could do.
    Fine }

/// The FPS worth aiming for on this screen.
pub fn target(aim: Aim, screen: f32, cap: Option<f32>) -> f32 {
    let s = if screen >= 30.0 { screen } else { 60.0 };
    let t = match aim { Aim::Looks => s.min(60.0), Aim::Balanced => s.min(100.0), Aim::Speed => s.min(240.0) };
    cap.map_or(t, |c| t.min(c))
}

/// A little more than the target, so heavier scenes still hold it.
const MARGIN: f32 = 1.08;
/// How much faster than the goal the average has to be, so the heavy places hold it too.
pub fn reserve(s: &Shot) -> f32 {
    if s.hard <= 0.0 { MARGIN } else if s.still { 1.12 } else { (s.fps / s.hard).clamp(1.0, 1.4) * 1.02 }
}
/// The 1% low that still feels smooth, as a share of the target.
pub const LOWS: f32 = 0.72;
pub fn need(s: &Shot, target: f32) -> Need {
    let slow = target / s.pace().max(1.0);
    match s.gpu {
        Some(g) if g < 90.0 && slow > 1.05 && (s.cpu >= 85.0 || s.core >= 92.0) => Need::Processor(slow),
        // Held by a limit: the unused part of the card says how fast it could go.
        Some(g) => {
            // Dips count as well, as long as the card is what causes them.
            let dips = if g >= 90.0 && s.low1 > 0.0 && !s.hitches() { (target * LOWS / s.low1).min(1.12) } else { 0.0 };
            Need::Card((target * reserve(s) / (s.fps.max(1.0) * (95.0 / g.clamp(20.0, 95.0)))).max(dips))
        }
        None if slow > 1.03 => Need::Card(slow * MARGIN),
        None => Need::Fine,
    }
}

/// New place on each ladder, and the FPS factor the changes should bring. `scale` corrects the
/// estimates with what the first round really did.
pub fn choose(l: &[Ladder], s: &Shot, target: f32, scale: f32) -> (Vec<usize>, f32) {
    let mut at: Vec<usize> = l.iter().map(|x| x.at).collect();
    let full = s.vram.zip(s.vram_total).map(|(u, t)| u / t.max(0.1));
    let mut time = 1.0f32;
    // Estimates are least sure on the way up, so each round goes only so far.
    let most = |k: Kind| if k == Kind::Light { 1 } else { 2 };
    let of = |x: &Ladder, from: usize, cpu: bool| x.saves(from, cpu, scale);
    // Overfull video memory makes every game stutter, whatever else is set.
    if full.is_some_and(|f| f > 0.95) && let Some(i) = l.iter().position(|x| x.kind == Kind::Textures && x.at > x.floor) { at[i] -= 1; }
    let mut lower = |goal: f32, cpu: bool| while time > goal {
        let next = (0..l.len()).filter(|&i| at[i] > l[i].floor && l[i].kind != Kind::Textures && of(&l[i], at[i], cpu) >= 0.0149 * scale)
            // The further something is already lowered, the more the next step hurts.
            .min_by(|&a, &b| { let hurt = |i: usize| l[i].kind.cost().2 * (1.0 + 0.7 * (l[i].steps.len() - 1 - at[i]) as f32) / of(&l[i], at[i], cpu); hurt(a).total_cmp(&hurt(b)) });
        let Some(i) = next else { break };
        time *= 1.0 - of(&l[i], at[i], cpu);
        at[i] -= 1;
    };
    match need(s, target) {
        Need::Card(n) if n > 1.03 => lower(1.0 / n, false),
        Need::Processor(n) => lower(1.0 / (n * MARGIN), true),
        // A game that dips needs its reserves.
        Need::Card(n) if n < 0.95 && (s.low1 <= 0.0 || s.hitches() || s.low1 >= target * LOWS * 0.95) => {
            let room = 1.0 / n;
            loop {
                let can = |i: usize| {
                    let x = &l[i];
                    if at[i] + 1 >= x.steps.len() || at[i] < x.at || at[i] >= x.at + most(x.kind) || !x.sure || x.kind == Kind::Model { return false; }
                    if x.kind == Kind::Textures { return full.is_some_and(|f| f < 0.7) && s.vram_total.is_some_and(|t| t >= 7.5); }
                    // Not when the processor is already close to its own limit.
                    if x.kind.cost().1 >= 0.03 && (s.cpu > 75.0 || s.core > 90.0) { return false; }
                    time / (1.0 - of(x, at[i] + 1, false)) <= room
                };
                let Some(i) = (0..l.len()).filter(|&i| can(i)).max_by(|&a, &b| { let gain = |i: usize| l[i].kind.cost().2 / (1.0 + 0.5 * at[i] as f32) / of(&l[i], at[i] + 1, false).max(0.02); gain(a).total_cmp(&gain(b)) }) else { break };
                at[i] += 1;
                time /= 1.0 - of(&l[i], at[i], false);
            }
        }
        _ => {}
    }
    (at, 1.0 / time)
}

/// The FPS factor that moving the settings to these places should bring.
pub fn effect(l: &[Ladder], at: &[usize], scale: f32) -> f32 {
    let cost = |l: &Ladder, i: usize| 1.0 - l.saves(i, false, scale);
    l.iter().zip(at).map(|(l, &a)| if a < l.at { (a + 1..=l.at).map(|i| 1.0 / cost(l, i)).product::<f32>() } else { (l.at + 1..=a).map(|i| cost(l, i)).product() }).product()
}

/// What a ready-made setup is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Goal { /// As fast as the screen shows, with the best picture that allows.
    #[default] Screen, /// Far above the screen's speed, for the lowest delay.
    Speed, /// The best picture that still plays well.
    Looks }
impl Goal {
    pub fn fps(self, screen: f32, cap: Option<f32>) -> f32 {
        let s = if screen >= 30.0 { screen } else { 60.0 };
        let t = match self { Self::Screen => s, Self::Speed => (s * 2.0).clamp(144.0, 360.0), Self::Looks => s.min(50.0) };
        cap.map_or(t, |c| t.min(c))
    }
}

/// The FPS to expect with the settings at these places, from a session measured at `base`.
pub fn expected(l: &[Ladder], s: &Shot, base: &[usize], at: &[usize], scale: f32) -> f32 {
    let ratio = |cpu: bool| -> f32 { l.iter().zip(base).zip(at).map(|((l, &b), &a)| {
        let cost = |i: usize| 1.0 - l.saves(i, cpu, scale);
        if a < b { (a + 1..=b).map(|i| 1.0 / cost(i)).product::<f32>() } else { (b + 1..=a).map(cost).product() }
    }).product() };
    let g = s.gpu.unwrap_or(95.0);
    let card = s.fps * (95.0 / g.clamp(20.0, 95.0)) * ratio(false);
    if g < 90.0 && (s.cpu >= 85.0 || s.core >= 92.0) { card.min(s.fps * ratio(true)) } else { card }
}
/// The highest places worth trying on this PC.
pub fn highest(l: &[Ladder], s: Option<&Shot>, base: &[usize]) -> Vec<usize> {
    let room = s.is_some_and(|s| s.vram.zip(s.vram_total).is_some_and(|(u, t)| t >= 7.5 && u / t < 0.8));
    // What the file does not tell may already be at its highest, and a newer DLSS model is not always better.
    l.iter().zip(base).map(|(x, &b)| if !x.sure || x.kind == Kind::Model || x.id == RECONSTRUCTION || x.kind == Kind::Textures && !room { b } else { x.steps.len() - 1 }).collect()
}
/// The last step down often saves more than needed. What is left over goes back into the picture.
pub fn refill(l: &[Ladder], s: &Shot, base: &[usize], mut at: Vec<usize>, scale: f32, want: f32, top: &[usize]) -> Vec<usize> {
    loop {
        let best = (0..l.len()).filter(|&i| at[i] < top[i] && l[i].kind != Kind::Textures).filter(|&i| { let mut a = at.clone(); a[i] += 1; expected(l, s, base, &a, scale) >= want })
            .max_by(|&a, &b| { let worth = |i: usize| l[i].kind.cost().2 * (1.0 + 0.7 * (l[i].steps.len() - 2 - at[i]) as f32); worth(a).total_cmp(&worth(b)) });
        let Some(i) = best else { return at };
        at[i] += 1;
    }
}
/// Starts from the best picture and takes away what costs the most for the least, until the goal is met.
/// `most` is where to start instead, such as an AI's choice. `deep` allows the lowest steps too.
pub fn ready(l: &[Ladder], known: Option<(&Shot, &[usize])>, fps: f32, goal: Option<Goal>, scale: f32, most: Option<&[usize]>) -> Vec<usize> {
    let start: Vec<usize> = known.map_or_else(|| l.iter().map(|x| x.at).collect(), |k| k.1.to_vec());
    let mut at: Vec<usize> = most.map_or_else(|| highest(l, known.map(|k| k.0), &start), <[usize]>::to_vec);
    let Some((s, base)) = known else {
        // Never measured: steps by feel, until a session tells more.
        for (x, a) in l.iter().zip(&mut at).filter(|(x, _)| x.sure && x.kind != Kind::Textures && x.kind != Kind::Model) {
            *a = match goal { Some(Goal::Looks) => *a, Some(Goal::Speed) => x.floor.min(*a), _ => (*a).saturating_sub((x.kind.cost().0 >= 0.05) as usize).max(x.floor.min(*a)) };
        }
        return at;
    };
    if s.vram.zip(s.vram_total).is_some_and(|(u, t)| u / t.max(0.1) > 0.95) { for (x, a) in l.iter().zip(&mut at).filter(|(x, _)| x.kind == Kind::Textures) { *a = (*a).min(x.at.saturating_sub(1).max(x.floor)); } }
    let want = if goal == Some(Goal::Speed) { fps } else {
        // Heavier scenes need a reserve, more so where the game was seen to dip.
        let dips = if s.low1 > 0.0 && s.gpu.is_some_and(|g| g >= 90.0) && !s.hitches() { (LOWS * s.fps / s.low1).clamp(1.0, 1.12) } else { 1.0 };
        fps * dips.max(if s.hard > 0.0 { reserve(s) } else { 1.05 })
    };
    // The full resolution comes first. Upscaling is used only as far as good-looking settings alone do not reach the goal,
    // and its lowest level only when nothing else does.
    let up = if goal == Some(Goal::Speed) { None } else { l.iter().position(|x| x.kind == Kind::Upscale) };
    let least = up.map_or(0, |u| l[u].floor.min(at[u]));
    let sure = learned(l);
    for r in (least..=up.map_or(0, |u| at[u])).rev() {
        let mut top = at.clone();
        if let Some(u) = up { top[u] = r; }
        // Flat light spoils a picture more than a little upscaling does.
        let low = |x: &Ladder| x.floor + (up.is_some() && r > 1 && x.kind == Kind::Light) as usize;
        let mut a = top.clone();
        // The lowest resolution looks so much worse that a hair less speed is the better deal.
        let want = if up.is_some() && least == 0 && r == 1 { want * 0.96 } else { want };
        // Where even the lowest would not reach the goal, steps that cost much picture for little speed are not taken.
        let lowest: Vec<usize> = l.iter().zip(&a).map(|(x, &a)| if x.kind == Kind::Textures || up.is_some() && x.kind == Kind::Upscale { a } else { low(x).min(a) }).collect();
        let out = goal != Some(Goal::Speed) && expected(l, s, base, &lowest, scale) < want;
        if out && r > least { continue; }
        for deep in [false, true] {
            if deep && goal != Some(Goal::Speed) { break; }
            loop {
                let now = expected(l, s, base, &a, scale);
                if now >= want { return refill(l, s, base, a, scale, want, &top); }
                let next = (0..l.len()).filter(|&i| Some(i) != up && l[i].kind != Kind::Textures && a[i] > if deep && l[i].kind != Kind::Upscale { 0 } else { low(&l[i]).min(a[i]) }).filter_map(|i| {
                    let mut b = a.clone();
                    b[i] -= 1;
                    let gain = expected(l, s, base, &b, scale) / now - 1.0;
                    // Beside measured costs, a small guess is no reason to lower anything.
                    (gain > if sure && !l[i].measured() { 0.04 } else { 0.008 }).then(|| (i, l[i].kind.cost().2 * (1.0 + 0.7 * (l[i].steps.len() - 1 - a[i]) as f32) / gain))
                }).filter(|x| !out || x.1 < STEEP)
                    // Beside measured costs a guess counts half.
                    .map(|(i, h)| (i, if sure && !l[i].measured() { h * 2.0 } else { h })).min_by(|a, b| a.1.total_cmp(&b.1));
                let Some((i, _)) = next else { break };
                a[i] -= 1;
            }
        }
        if r == least { return a; }
    }
    at
}

/// The picture lost for each share of speed won, above which a step is not worth it.
const STEEP: f32 = 130.0;
/// The best picture that holds the goal. What is free stays at its highest. None where the card does not decide.
pub fn solve(l: &[Ladder], s: &Shot, target: f32, goal: Goal, scale: f32) -> Option<Vec<usize>> {
    if goal == Goal::Speed || s.gpu.is_none() || !matches!(need(s, target), Need::Card(_)) { return None; }
    let base: Vec<usize> = l.iter().map(|x| x.at).collect();
    // What was never measured goes up two steps at most, apart from the resolution, which matters most.
    let top: Vec<usize> = l.iter().zip(highest(l, Some(s), &base)).map(|(x, t)| if x.measured() || matches!(x.kind, Kind::Textures | Kind::Upscale) { t } else { t.min(x.at + 2) }).collect();
    let at = ready(l, Some((s, &base)), target, Some(goal), scale, Some(&top));
    // Without measured costs, a setup that already fits is not stirred up for a guess.
    let same = l.iter().zip(&at).all(|(x, &a)| x.kind != Kind::Upscale || x.at == a);
    if !learned(l) && same && matches!(need(s, target), Need::Card(n) if (0.9..=1.03).contains(&n)) { return Some(base); }
    Some(at)
}
/// Enough costs are known from this PC to rely on them.
pub fn learned(l: &[Ladder]) -> bool { l.iter().filter(|x| x.measured()).count() >= 3 }
/// The resolution is at its very lowest.
pub fn blurred(l: &[Ladder]) -> bool { l.iter().any(|x| x.kind == Kind::Upscale && x.at == 0) }
/// The picture is drawn smaller than the screen and enlarged.
pub fn upscaled(l: &[Ladder]) -> bool { l.iter().any(|x| x.kind == Kind::Upscale && x.at + 1 < x.steps.len()) }

#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct Edit { pub group: String, pub key: String, pub old: String, pub new: String }
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Change { pub name: String, pub from: String, pub to: String, pub why: String, pub edits: Vec<Edit>, /// Where the game's own menu has it.
    pub menu: String }
/// Something to set in the game's own menu.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Tip { pub name: String, pub value: String, pub why: String }

fn why(k: Kind, up: bool) -> &'static str {
    if up { return if k == Kind::Textures { "Your video memory has room for it" } else { "There is speed to spare" }; }
    match k {
        Kind::Upscale => "Large gain, small loss of sharpness", Kind::Rays | Kind::Light => "Very heavy for its effect", Kind::Shadows => "Heavy, hard to notice while playing", Kind::Reflections => "Heavy, seen only in some places",
        Kind::Fog => "Heavy, hard to tell apart", Kind::Hair => "Very heavy, small effect", Kind::People => "Work for the processor", Kind::Distance => "Work for the processor and the graphics card", Kind::Textures => "Video memory is full", Kind::Model => "4.5 is much slower on RTX 20 and 30 cards",
        _ => "Some gain, hard to notice",
    }
}

impl Profile {
    /// The edits that bring the file to the chosen places.
    pub fn changes(&self, at: &[usize], reasons: &BTreeMap<String, String>) -> Vec<Change> {
        let model = self.ladders.iter().zip(at).any(|(l, a)| l.kind == Kind::Model && l.at != *a);
        let mut all: Vec<Change> = self.ladders.iter().zip(at).filter_map(|(l, &a)| {
            let to = &l.steps[a];
            if l.at == a {
                // Another DLSS version may bring its own sharpness, so that is checked along with it.
                let hold = to.set.iter().map(|(g, k, v)| Edit { group: g.clone(), key: k.clone(), old: v.clone(), new: v.clone() }).collect();
                return (model && l.kind == Kind::Upscale).then(|| Change { name: l.name.clone(), from: to.label.clone(), to: to.label.clone(), why: "Can change along with the DLSS version".into(), edits: hold, menu: l.menu.into() });
            }
            Some(Change { name: l.name.clone(), from: if l.sure { l.steps[l.at].label.clone() } else { "Game default".into() }, to: to.label.clone(), why: reasons.get(&l.id).cloned().unwrap_or_else(|| why(l.kind, a > l.at).into()), edits: self.edits(&to.set), menu: l.menu.into() })
        }).collect();
        // In the order of the game's own pages, so nobody goes back and forth.
        all.sort_by_key(|c| (!c.menu.starts_with("Video"), !c.menu.ends_with("Mode")));
        all
    }
    fn edits(&self, set: &[(String, String, String)]) -> Vec<Edit> {
        set.iter().filter_map(|(g, k, v)| {
            // A quality level at its default has no line yet. It gets one, and loses it again when undone.
            let old = self.doc.get(g, k).or_else(|| (g.starts_with('@') && optional(k)).then_some(""))?; (!same(old, v)).then(|| Edit { group: g.clone(), key: k.clone(), old: old.into(), new: v.clone() }) }).collect()
    }
    /// Raises a frame rate limit that is below the target. A game's own limit of 0 is no limit.
    pub fn unlimit(&self, target: f32) -> Option<Change> {
        let l = self.limiter.as_ref()?;
        let old = self.doc.get(&l.group, &l.key)?;
        let now = old.parse::<f32>().ok()?;
        if now <= 0.0 || now >= target - 1.0 { return None; }
        let v = l.values.iter().find(|&&v| v as f32 >= target - 1.0).copied().unwrap_or(0);
        // Written the way the file writes it: "0" or "0.000000".
        let text = match old.split_once('.') { Some((_, d)) => format!("{v}.{}", "0".repeat(d.len())), None => v.to_string() };
        Some(Change { name: "Frame rate limit".into(), from: format!("{now:.0}"), to: if v == 0 { "None".into() } else { v.to_string() }, why: "It held the game below your screen's speed".into(), edits: vec![Edit { group: l.group.clone(), key: l.key.clone(), old: old.into(), new: text }], menu: String::new() })
    }
    pub fn extra(&self) -> Vec<Edit> { self.edits(&self.also) }

    /// What the file says, the heavy settings first. Only what is really written there.
    pub fn reading(&self) -> Vec<(String, String)> {
        let preset = self.doc.preset().filter(|p| NAMED.contains(p));
        let mut l: Vec<_> = self.ladders.iter().filter(|l| l.sure && (preset.is_none() || !l.id.ends_with("LevelSelect") || self.doc.text.contains(&format!("Name=\"{}\"", l.id)))).collect();
        l.sort_by_key(|l| match l.kind { Kind::Light => 0, Kind::Shadows => 1, Kind::Distance => 2, Kind::Upscale => 3, Kind::Rays => 4, Kind::Textures => 5, _ => 6 });
        preset.map(|p| ("Preset".to_string(), p.to_string())).into_iter().chain(l.into_iter().map(|l| (l.name.clone(), l.steps[l.at].label.clone()))).collect()
    }
    /// Id, name and value of every setting the file really tells.
    pub fn values(&self) -> Vec<(String, String, String)> {
        let names = self.reading();
        let mut v: Vec<_> = self.ladders.iter().filter(|l| l.sure).map(|l| (l.id.clone(), l.name.clone(), l.steps[l.at].label.clone())).collect();
        v.sort_by_key(|x| names.iter().position(|n| n.0 == x.1).unwrap_or(99));
        v
    }
    /// Every value in the parts of the file that hold graphics settings: some have no steps while they are off.
    /// What belongs to the screen, and not to the quality, is left out.
    pub fn raw(&self) -> Vec<(String, String, String)> {
        const SCREEN: &[&str] = &["resolutionsize", "resolutionx", "resolutiony", "screen", "window", "position", "monitor", "display", "adapter", "outputindex", "refresh", "version", "last", "hdr", "framerate", "fps", "vsync", "volume", "audio", "benchmark", "width", "height", "gamma", "brightness"];
        let mut groups: Vec<&String> = self.ladders.iter().flat_map(|l| l.steps[l.at].set.iter().map(|s| &s.0)).filter(|g| !g.starts_with('@')).collect();
        groups.sort();
        groups.dedup();
        groups.into_iter().flat_map(|g| self.doc.pairs(g).into_iter().map(move |(k, v)| (g.clone(), k, v))).filter(|x| { let k = x.1.to_lowercase(); !SCREEN.iter().any(|s| k.contains(s)) }).collect()
    }
    /// Every other setting in the file that may matter for speed: group, key and value.
    pub fn others(&self) -> Vec<(String, String, String)> {
        const NOT: &[&str] = &["resolution", "screen", "window", "position", "monitor", "display", "adapter", "device", "refresh", "version", "last", "hdr", "framerate", "fps", "vsync", "volume", "audio", "sound", "music", "voice", "benchmark", "width", "height", "gamma", "brightness", "contrast", "mouse", "key", "pad", "controller", "language", "subtitle", "camera", "fov", "font", "hud", "sensitiv", "invert", "vibrat", "reflex", "color", "tutorial", "account", "language", "preset"];
        let mut all = vec![];
        if self.doc.text.contains("<EngineOptionSave ") {
            let area = self.doc.text.split_once("<EngineOptionGraphics ").and_then(|x| x.1.split_once("</EngineOptionGraphics>")).map_or("", |x| x.0);
            for t in area.split('<').skip(1) {
                let of = |a: &str| t.split_once(&format!(" {a}=\"")).and_then(|x| x.1.split_once('"')).map(|x| x.0.to_string());
                for a in ["_value", "_select"] { if let (Some(n), Some(v)) = (of("Name"), of(a)) { all.push((format!("@{a}"), n, v)); } }
            }
        } else if self.doc.xml { all = self.raw(); } else {
            let groups: Vec<&str> = self.doc.text.lines().map(str::trim).filter(|t| t.starts_with('[') && t.ends_with(']')).map(|t| &t[1..t.len() - 1]).collect();
            for g in groups { all.extend(self.doc.pairs(g).into_iter().map(|(k, v)| (g.to_string(), k, v))); }
        }
        let own: Vec<(&str, &str)> = self.ladders.iter().flat_map(|l| l.steps.iter().flat_map(|s| s.set.iter().map(|x| (x.0.as_str(), x.1.as_str())))).collect();
        all.retain(|(g, k, v)| { let n = k.to_lowercase(); !NOT.iter().any(|s| n.contains(s)) && !own.contains(&(g.as_str(), k.as_str())) && !v.is_empty() && v.len() < 24 && v.chars().all(|c| c.is_alphanumeric() || " .%_-".contains(c)) });
        all
    }
    /// Adds the settings that were found in this game's file, with the two values the game itself has written.
    pub fn add_found(&mut self, found: &[Found]) {
        for f in found {
            if self.ladders.iter().any(|l| l.steps.iter().any(|s| s.set.iter().any(|x| x.0 == f.group && x.1 == f.key))) { continue; }
            // Only lines that can come and go may be missing.
            if [&f.low, &f.high].iter().any(|v| v.is_empty()) && !(f.group.starts_with('@') && optional(&f.key)) { continue; }
            let now = self.doc.get(&f.group, &f.key);
            let Some(at) = [&f.low, &f.high].iter().position(|v| same(v, now.unwrap_or_default())) else { continue };
            let one = |v: &String, other: &String| Step { label: value_name(v, other), set: vec![(f.group.clone(), f.key.clone(), v.clone())] };
            self.ladders.push(Ladder { id: f.key.clone(), name: key_name(&f.key), kind: key_kind(&f.key), steps: vec![one(&f.low, &f.high), one(&f.high, &f.low)], at, floor: 0, cost: vec![0.0, f.cost], real: vec![false, true], sure: true, menu: "" });
        }
    }
    /// The places in the file Vanta relies on. What the game leaves out now and then does not count.
    pub fn keys(&self) -> Vec<(String, String, String)> {
        self.ladders.iter().filter(|l| l.id != RECONSTRUCTION && !optional(&l.id)).flat_map(|l| l.steps[l.at].set.iter().map(|s| (s.0.clone(), s.1.clone(), l.name.clone()))).filter(|k| self.doc.get(&k.0, &k.1).is_some()).collect()
    }
    /// The form of the file, where it says so itself. Crimson Desert counts its versions.
    pub fn form(&self) -> String {
        let v = self.doc.text.split_once("ReflectObjectXMLDataVersion=\"").and_then(|x| x.1.split_once('"')).map(|x| x.0);
        v.map_or(String::new(), |v| format!("{v} {}", self.doc.preset().is_some() || self.doc.text.contains("<EngineOptionGraphics ")))
    }
    /// Where each setting stands, to notice later that the game has saved something else.
    pub fn places(&self) -> Vec<(String, usize)> { self.ladders.iter().map(|l| (l.id.clone(), l.at)).collect() }
    /// Settings that now stand higher than when the list was made, and not because the list asked for it.
    /// Then the list was made from an old file. Lower values are the user's own way to tune.
    pub fn raised(&self, was: &[(String, usize)], asked: &[(String, usize)]) -> Vec<String> {
        let find = |l: &[(String, usize)], id: &str| l.iter().find(|x| x.0 == id).map(|x| x.1);
        // Another DLSS version brings its own sharpness along.
        let model = self.ladders.iter().any(|l| l.kind == Kind::Model && find(asked, &l.id).is_some());
        self.ladders.iter().filter(|l| l.sure && !(model && l.kind == Kind::Upscale))
            .filter(|l| find(was, &l.id).is_some_and(|w| l.at > w) && find(asked, &l.id) != Some(l.at)).map(|l| l.id.clone()).collect()
    }
    /// The same changes with the old values the file has now, so undo brings back what was really there.
    pub fn fresh(&self, mut all: Vec<Change>) -> Vec<Change> {
        for c in &mut all {
            let mut other = false;
            for e in &mut c.edits { let now = self.doc.get(&e.group, &e.key).unwrap_or_default(); if !same(now, &e.old) { e.old = now.into(); other = true; } }
            if other && let Some(l) = self.ladders.iter().find(|l| l.name == c.name && l.sure) { c.from = l.steps[l.at].label.clone(); }
        }
        all
    }
}
/// A setting Vanta did not know, noticed when the user changed it in the game's menu and its cost was measured.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct Found { pub group: String, pub key: String, /// The faster value and the prettier one, as the game wrote them. Empty while the game leaves the line out.
    pub low: String, pub high: String, pub cost: f32 }
fn value_name(v: &str, other: &str) -> String {
    let on = |v: &str| match v.to_lowercase().as_str() { "true" | "on" => Some(true), "false" | "off" => Some(false), _ => None };
    match on(v).or_else(|| if v.is_empty() { on(other).map(|o| !o) } else { None }) { Some(true) => "On".into(), Some(false) => "Off".into(), None if v.is_empty() => "Game default".into(), None => v.into() }
}
/// "_enableContactShadows" or "bUseRayTracing" as words.
pub fn key_name(key: &str) -> String {
    let mut k = key.rsplit('.').next().unwrap_or(key).trim_matches('_');
    for p in ["enable", "Enable", "bUse", "bEnable", "use", "is"] { if let Some(r) = k.strip_prefix(p) && r.starts_with(char::is_uppercase) { k = r; } }
    if let Some(r) = k.strip_prefix('b') && r.starts_with(char::is_uppercase) { k = r; }
    for e in ["LevelSelect", "Select", "Quality"] { if let Some(r) = k.strip_suffix(e) && r.len() > 2 { k = r; } }
    let mut out = String::new();
    let mut small = false;
    for c in k.chars() {
        if c == '_' { if !out.ends_with(' ') { out.push(' '); } small = false; continue; }
        if c.is_uppercase() && small { out.push(' '); }
        out.push(if out.is_empty() { c.to_ascii_uppercase() } else if small && c.is_uppercase() { c.to_ascii_lowercase() } else { c });
        small = c.is_lowercase();
    }
    out
}
fn key_kind(key: &str) -> Kind {
    let k = key.to_lowercase();
    for (w, kind) in [("raytrac", Kind::Rays), ("shadow", Kind::Shadows), ("reflect", Kind::Reflections), ("illumination", Kind::Light), ("lumen", Kind::Light), ("light", Kind::Light), ("fog", Kind::Fog), ("volumetric", Kind::Fog), ("cloud", Kind::Fog), ("occlusion", Kind::Occlusion), ("foliage", Kind::Plants), ("grass", Kind::Plants),
        ("hair", Kind::Hair), ("water", Kind::Water), ("crowd", Kind::People), ("distance", Kind::Distance), ("texture", Kind::Textures), ("displace", Kind::Surface), ("tessell", Kind::Surface)] { if k.contains(w) { return kind; } }
    Kind::Effects
}
/// Moves the finished file into place. A virus scanner may hold a new file for a moment, so it is tried for up to two seconds.
fn put(tmp: &Path, to: &Path) -> io::Result<()> {
    let mut left = 20;
    loop {
        match fs::rename(tmp, to) {
            Err(e) if left > 0 && matches!(e.raw_os_error(), Some(5 | 32)) => { left -= 1; std::thread::sleep(std::time::Duration::from_millis(100)); }
            r => return r,
        }
    }
}
/// When a file was last written, in seconds since 1970.
pub fn saved(file: &Path) -> i64 { fs::metadata(file).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64) }
/// The first `n` values that were read, as one line.
pub fn read_text(all: &[(String, String)], n: usize) -> String { all.iter().take(n).map(|(a, b)| format!("{a} {b}")).collect::<Vec<_>>().join(", ") }
/// A short diary of tuning on this PC, to find out later what went wrong.
pub fn diary(line: &str) {
    use std::io::Write;
    let f = config::data_dir().join("tune.log");
    if fs::metadata(&f).is_ok_and(|m| m.len() > 200_000) { let _ = fs::rename(&f, f.with_extension("old.log")); }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(f) { let _ = writeln!(f, "{} {line}", crate::history::stamp_text(crate::history::now())); }
}

// ---- writing and undoing --------------------------------------------------
/// What was changed for a game, so it can be put back.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Record { pub when: i64, pub game: String, pub file: String, pub ai: bool, pub target: f32, pub before: Shot, pub after: Option<Shot>, pub changes: Vec<Change>, pub extra: Vec<Edit> }

const FILE: &str = "tune.json";
pub fn records() -> BTreeMap<String, Record> { config::load(FILE).unwrap_or_default() }
pub fn keep(id: &str, r: Option<Record>) -> Result<(), String> {
    let mut all = records();
    match r { Some(r) => { all.insert(id.into(), r); } None => { all.remove(id); } }
    config::save(FILE, &all).map_err(|e| e.to_string())
}

/// Copies the file aside, then writes. The copy from before the first change is never replaced.
/// The file from before a preset was written out as single values.
const WHOLE: &str = "with-preset.bak";
fn folder(id: &str) -> PathBuf { config::data_dir().join("tune").join(id.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>()) }
pub fn write(id: &str, file: &Path, edits: &[Edit]) -> Result<(), String> {
    let mut d = Doc::open(file).ok_or("The game's settings file could not be read.")?;
    let safe = folder(id);
    fs::create_dir_all(&safe).map_err(|e| e.to_string())?;
    let copy = safe.join(file.file_name().unwrap_or_default());
    if !copy.exists() { fs::copy(file, &copy).map_err(|e| format!("No backup could be made, so nothing was changed: {e}"))?; }
    let mut keys: Vec<(String, String)> = vec![];
    if d.text.contains("<EngineOptionSave ") { keys = crimson(d.clone(), false).ladders.iter().filter(|l| l.id.ends_with("LevelSelect")).map(|l| { let s = &l.steps[0].set[0]; (s.0.clone(), s.1.clone()) }).collect(); }
    if edits.iter().any(|e| e.group.starts_with('@') && optional(&e.key) && !e.new.is_empty()) {
        // The preset cannot be put together again from single values, so the file as it was is kept for that.
        let before = d.bytes();
        if d.spell_out(&keys) { fs::write(safe.join(WHOLE), before).map_err(|e| format!("No backup could be made, so nothing was changed: {e}"))?; }
    }
    for e in edits { if !(if e.new.is_empty() { d.get(&e.group, &e.key).is_none() || d.drop_line(&e.key) } else { d.set(&e.group, &e.key, &e.new) }) { return Err(format!("{} is no longer in the settings file. Nothing was changed.", e.key)); } }
    d.save().map_err(|e| format!("The settings file could not be written: {e}"))
}

/// Edits that are no longer in the file, because the game put its own values back.
/// Which changes the game's file already shows, so the list can tick them off.
pub fn held(file: &Path, all: &[Change]) -> Vec<bool> {
    let d = Doc::open(file);
    // A line that is gone means a preset or the game's default was picked: Crimson Desert leaves those out.
    all.iter().map(|c| !c.edits.is_empty() && d.as_ref().is_some_and(|d| c.edits.iter().all(|e| d.get(&e.group, &e.key).map_or_else(|| e.key == RECONSTRUCTION && e.new == "False" || is_switch(&e.key) && e.new != "False" || e.group.starts_with('@') && e.key != RECONSTRUCTION && !is_switch(&e.key) && match d.preset() { Some(p) if NAMED.contains(&p) => p == e.new, _ => !e.old.is_empty() }, |v| same(v, &e.new))))).collect()
}
pub fn reverted(file: &Path, edits: &[Edit]) -> usize { Doc::open(file).map_or(0, |d| edits.iter().filter(|e| d.get(&e.group, &e.key).map_or(!e.group.starts_with('@'), |v| !same(v, &e.new))).count()) }

/// Puts the old values back. What the user has changed since then stays.
pub fn undo(id: &str) -> Result<usize, String> {
    let r = records().remove(id).ok_or("There is nothing to undo for this game.")?;
    let path = Path::new(&r.file);
    let d = Doc::open(path).ok_or("The game's settings file could not be read.")?;
    let back: Vec<Edit> = r.changes.iter().flat_map(|c| &c.edits).chain(&r.extra).filter(|e| d.get(&e.group, &e.key).map_or(e.group.starts_with('@'), |v| same(v, &e.new))).map(|e| Edit { new: e.old.clone(), old: e.new.clone(), ..e.clone() }).collect();
    let whole = folder(id).join(WHOLE);
    if let Ok(b) = fs::read(&whole) {
        let tmp = path.with_extension("vanta-tmp");
        fs::write(&tmp, b).and_then(|_| put(&tmp, path)).map_err(|e| format!("The settings file could not be written: {e}"))?;
        let _ = fs::remove_file(&whole);
    } else { write(id, path, &back)?; }
    // The next first change starts from here.
    let _ = keep(id, None);
    Ok(back.len())
}

/// Joins a second round with the first, so undo goes back to the very start.
pub fn join(old: Vec<Change>, new: Vec<Change>) -> Vec<Change> {
    let mut all = old;
    for mut c in new {
        if let Some(o) = all.iter_mut().find(|o| o.name == c.name) {
            for e in &mut c.edits { if let Some(x) = o.edits.iter().find(|x| x.group == e.group && x.key == e.key) { e.old = x.old.clone(); } }
            for x in &o.edits { if !c.edits.iter().any(|e| e.group == x.group && e.key == x.key) { c.edits.push(x.clone()); } }
            c.from = o.from.clone();
            *o = c;
        } else { all.push(c); }
    }
    all.retain(|c| c.from != c.to);
    all
}

/// Advice for a game whose settings Vanta does not change itself. Vanta cannot see what is set now,
/// so when a game is too slow, no advice may read as a reason to raise something.
pub fn guide(s: &Shot, target: f32, dlss: bool) -> Vec<Tip> {
    let tip = |n: &str, v: &str, w: &str| Tip { name: n.into(), value: v.into(), why: w.into() };
    let up = if dlss { "DLSS" } else { "FSR or XeSS" };
    match need(s, target) {
        Need::Card(n) if n > 1.03 => {
            let mut t = vec![tip("Ray tracing", "Off", "Very heavy for its effect"), tip("Shadows", if n > 1.3 { "Medium or lower" } else { "High or lower" }, "Heavy, hard to notice while playing"),
                tip("Volumetric fog or clouds", "Medium or lower", "Heavy, hard to tell apart"), tip("Reflections", "Medium or lower", "Heavy, seen only in some places")];
            if n > 1.2 { t.push(tip("Global illumination", "Medium or lower", "Heavy in newer games")); t.push(tip("Ambient occlusion", "Medium or lower", "Some gain")); }
            t.push(tip(up, if n > 1.45 { "Balanced or faster" } else { "Quality or faster" }, "Only if the goal is still missed after the others"));
            if n > 1.9 { t.push(tip("Overall preset", "Low", "The gap is large")); }
            t
        }
        Need::Processor(_) => vec![tip("Crowds, traffic or population", "Low or medium", "Work for the processor"), tip("View or draw distance", "Medium or lower", "Work for the processor"), tip("Physics and simulation", "Medium or lower", "Work for the processor"), tip("Shadows", "Medium or lower", "Also work for the processor"), tip("Ray tracing", "Off", "Also heavy for the processor")],
        Need::Card(n) if n < 0.9 => vec![tip(up, if n < 0.75 { "Off, or DLAA" } else { "Quality" }, "There is speed to spare for a sharper picture"), tip("Textures", "Highest that fits your video memory", "Costs almost no speed"), tip("Shadows", "One step higher", "There is speed to spare"), tip("Reflections and lighting", "One step higher", "There is speed to spare")],
        _ => vec![],
    }
}

#[cfg(test)]
pub fn sample_of(d: Doc) -> Profile { gta(d) }
/// A small settings file for tests, with or without its effects line.
#[cfg(test)]
pub fn sample_profile(level: &str, effects: bool) -> Profile {
    let n = LEVELS.iter().position(|l| *l == level).unwrap();
    let fx = if effects { format!("<ParticleQuality value=\"{}\" />", n.min(2)) } else { String::new() };
    let text = format!("<Settings><graphics><ShadowQuality value=\"{n}\" /><ReflectionQuality value=\"{n}\" /><GrassQuality value=\"{n}\" /><WaterQuality value=\"{}\" />{fx}</graphics></Settings>", n.min(2));
    let mut d = Doc { path: PathBuf::from("sample.xml"), text, coding: Coding::Utf8, xml: true };
    d.path = PathBuf::from("sample.xml");
    gta(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn doc(name: &str, bytes: &[u8]) -> Doc {
        // Tests run side by side, so each gets a folder of its own.
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!("vanta-tune-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join(name), bytes).unwrap();
        Doc::open(&d.join(name)).unwrap()
    }
    const RDR: &str = "<?xml version=\"1.0\"?>\r\n<rage>\r\n  <graphics>\r\n    <shadowQuality>kSettingLevel_Ultra</shadowQuality>\r\n    <volumetricsQuality>kSettingLevel_Custom</volumetricsQuality>\r\n    <reflectionQuality>kSettingLevel_High</reflectionQuality>\r\n    <dlssQuality value=\"2\" />\r\n  </graphics>\r\n  <advancedGraphics>\r\n    <reflectionMSAA value=\"3\" />\r\n  </advancedGraphics>\r\n</rage>";

    #[test]
    fn edits_change_only_their_value() {
        let mut d = doc("a.xml", RDR.as_bytes());
        assert!(d.set("graphics", "shadowQuality", "kSettingLevel_High") && d.set("advancedGraphics", "reflectionMSAA", "0"));
        d.save().unwrap();
        assert_eq!(fs::read_to_string(&d.path).unwrap(), RDR.replace("<shadowQuality>kSettingLevel_Ultra", "<shadowQuality>kSettingLevel_High").replace("MSAA value=\"3\"", "MSAA value=\"0\""));
        assert!(!d.set("graphics", "missing", "1") && !d.set("graphics", "shadowQuality", "x</a>") && !d.set("graphics", "reflectionMSAA", "1"));
        let mut i = doc("b.ini", b"[A]\r\nX=1\r\nXY=5\r\n[B]\r\nX = 2\r\nE=\r\n");
        assert_eq!((i.get("A", "X"), i.get("B", "X"), i.get("B", "XY"), i.get("B", "E")), (Some("1"), Some("2"), None, Some("")));
        assert!(i.set("B", "X", "33") && i.set("B", "E", "k"));
        assert_eq!(i.text, "[A]\r\nX=1\r\nXY=5\r\n[B]\r\nX = 33\r\nE=k\r\n");
    }
    #[test]
    fn keeps_the_coding_of_the_file() {
        let wide = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        let t = "<?xml?><config><A>MAX</A></config>";
        for b in [wide(t), [vec![0xff, 0xfe], wide(t)].concat(), t.as_bytes().to_vec(), [&[0xef, 0xbb, 0xbf], t.as_bytes()].concat(), b"[S]\nN=caf\xe9\nA=MAX\n".to_vec()] {
            let mut d = doc("c.xml", &b);
            let g = if d.xml { "config" } else { "S" };
            assert_eq!(d.bytes(), b);
            assert!(d.set(g, "A", "LOW") && d.set(g, "A", "MAX"));
            assert_eq!(d.bytes(), b);
        }
    }
    #[test]
    fn custom_values_are_left_alone() {
        let p = red_dead(doc("d.xml", RDR.as_bytes()));
        assert_eq!(p.ladders.iter().map(|l| (l.name.as_str(), l.at)).collect::<Vec<_>>(), [("Shadows", 3), ("Reflections", 2), ("Reflection smoothing", 1)]);
    }
    const CRIMSON: &str = "<EngineOptionSave ReflectObjectXMLDataVersion=\"9\" _selectPreset=\"High\">\n\t<OptionStringVector Name=\"_upscaleModeSelect\" _value=\"NVIDIA DLSS 4.5\"/>\n\t<EnumSelectResolutionScale Name=\"_upscaleResolution\" _select=\"59%\">\n\t\t<E _mode=\"67%\"/><E _mode=\"59%\"/><E _mode=\"50%\"/>\n\t</EnumSelectResolutionScale>\n\t<EnumSelectQualityLevel Name=\"_shadowQualityLevelSelect\" _select=\"Medium\"/>\n\t<EnumSelectQualityLevel Name=\"_lightingQualityLevelSelect\" _select=\"Cinematic\"/>\n\t<EnumSelectQualityLevel Name=\"_waterQualityLevelSelect\"/>\n\t<OptionStringVector Name=\"_postProcessingQualityLevelSelect\" _value=\"Cinematic\"/>\n</EngineOptionSave>\n";
    #[test]
    fn crimson_desert_is_read_and_only_lowered_when_slow() {
        let mut p = crimson(doc("u.xml", CRIMSON.as_bytes()), true);
        // The others have no line of their own, so the game uses its default for them.
        assert_eq!(p.ladders.iter().filter(|l| l.sure).map(|l| (l.name.as_str(), l.steps[l.at].label.as_str())).collect::<Vec<_>>(), [("Lighting", "Cinematic"), ("Shadows", "Medium"), ("Post effects", "Cinematic"), ("Upscaling", "Balanced"), ("DLSS version", "NVIDIA DLSS 4.5"), ("Ray Reconstruction", "Off")]);
        let (at, gain) = choose(&p.ladders, &shot(52.0, Some(99.0)), 75.0, 1.0);
        let g = p.changes(&at, &BTreeMap::new());
        assert_eq!((g[0].menu.as_str(), g[0].to.as_str(), g[1].menu.as_str(), g[1].to.as_str()), ("Video > Upscale Mode", "NVIDIA DLSS 4.0", "Video > Upscale Resolution", "Performance"));
        // Ticked off as the game writes them, one by one.
        let mut f = p.doc.clone();
        f.path = std::env::temp_dir().join(format!("vanta-held-{}.xml", std::process::id()));
        fs::write(&f.path, f.bytes()).unwrap();
        assert!(held(&f.path, &g).iter().all(|h| !h));
        for e in &g[0].edits { assert!(f.set(&e.group, &e.key, &e.new)); }
        f.save().unwrap();
        let h = held(&f.path, &g);
        fs::remove_file(&f.path).unwrap();
        assert!(h[0] && h[1..].iter().all(|h| !h) && held(&f.path, &g).iter().all(|h| !h));
        assert!((gain - effect(&p.ladders, &at, 1.0)).abs() < 0.01 && gain > 1.4 && at.iter().zip(&p.ladders).all(|(a, l)| *a <= l.at && *a >= l.floor));
        assert_eq!(p.extra().len(), 1);
        assert!(p.doc.set("@_select", "_lightingQualityLevelSelect", "High") && p.doc.set("@_selectPreset", "<EngineOptionSave", "Custom") && p.doc.set("@_value", "_postProcessingQualityLevelSelect", "Low"));
        // A missing one is added, but nothing is ever written twice or outside its group.
        let mut d = doc("v.xml", b"<A>\n<EngineOptionGraphics Name=\"g\" T=\"x\">\n</EngineOptionGraphics>\n</A>");
        assert!(d.set("@_select", "_waterQualityLevelSelect", "Low") && d.set("@_select", "_waterQualityLevelSelect", "High") && !d.set("@_select", "_upscaleResolution", "50%") && !d.set("graphics", "x", "1"));
        assert_eq!(d.text, "<A>\n<EngineOptionGraphics Name=\"g\" T=\"x\">\n\t\t\t<EnumSelectQualityLevel Name=\"_waterQualityLevelSelect\" _select=\"High\"/>\n</EngineOptionGraphics>\n</A>");
        assert!(!p.doc.set("@_select", "_waterQualityLevelSelect", "Low") && !p.doc.set("@_select", "_postProcessingQualityLevelSelect", "Low"));
        assert_eq!(p.doc.text, CRIMSON.replace("_selectPreset=\"High\"", "_selectPreset=\"Custom\"").replace("lightingQualityLevelSelect\" _select=\"Cinematic", "lightingQualityLevelSelect\" _select=\"High").replace("_value=\"Cinematic", "_value=\"Low"));
    }
    /// What the game wrote on a real PC after its Ultra preset was picked.
    const PRESET: &str = "<EngineOptionSave ReflectObjectXMLDataVersion=\"9\" _selectPreset=\"Ultra\">\n\t<EngineOption Name=\"_option\" Template=\"/OS_M_Windows::Ultra.engineoption\" _check__graphicsOption=\"True\">\n\t\t<EngineOptionResolution Name=\"_resolutionOption\">\n\t\t\t<OptionStringVector Name=\"_upscaleModeSelect\" _value=\"NVIDIA DLSS 4.0\"/>\n\t\t\t<EnumSelectResolutionScale Name=\"_upscaleResolution\" _select=\"67%\"><E _mode=\"67%\"/><E _mode=\"59%\"/><E _mode=\"50%\"/></EnumSelectResolutionScale>\n\t\t</EngineOptionResolution>\n\t</EngineOption>\n</EngineOptionSave>\n";
    #[test]
    fn a_preset_is_written_out_and_put_back() {
        let p = crimson(doc("p.xml", PRESET.as_bytes()), true);
        let level = |p: &Profile, n: &str| p.ladders.iter().find(|l| l.name == n).map(|l| l.steps[l.at].label.clone()).unwrap();
        assert!(level(&p, "Lighting") == "Ultra" && level(&p, "Shadows") == "Ultra");
        let (at, _) = choose(&p.ladders, &shot(54.0, Some(98.0)), 74.0, 1.0);
        let c = p.changes(&at, &BTreeMap::new());
        // Everything listed is really written, apart from what the file can never show.
        assert!(c.len() > 2 && c.iter().all(|c| !c.edits.is_empty() || c.name == "Ray Reconstruction"), "{c:?}");
        let mut d = p.doc.clone();
        let keys: Vec<_> = p.ladders.iter().filter(|l| l.id.ends_with("LevelSelect")).map(|l| (l.steps[0].set[0].0.clone(), l.id.clone())).collect();
        assert!(keys.len() == 11 && d.spell_out(&keys) && !d.spell_out(&keys));
        for e in c.iter().flat_map(|c| &c.edits) { assert!(d.set(&e.group, &e.key, &e.new)); }
        assert!(d.text.contains("::Default.engineoption\"") && !d.text.contains("::Ultra") && d.text.matches("LevelSelect\"").count() == 11);
        let q = crimson(d, true);
        for (l, a) in p.ladders.iter().zip(&at).filter(|(l, _)| l.id.ends_with("LevelSelect")) { assert_eq!(level(&q, &l.name), l.steps[*a].label, "{}", l.name); }
        // A line that was added goes away again.
        let mut d = doc("w.xml", b"<A>\n<EngineOptionGraphics Name=\"g\" T=\"x\">\n</EngineOptionGraphics>\n</A>");
        let old = d.text.clone();
        assert!(d.set("@_select", "_waterQualityLevelSelect", "Low") && d.drop_line("_waterQualityLevelSelect") && d.text == old);
    }
    /// Walking through a level: most of it fast, a fifth heavy.
    #[test]
    fn the_heavy_places_have_to_hold_the_goal() {
        let walk = |fps: &[f32]| { let mut r = Route::default(); for f in fps { for _ in 0..(f * 3.05) as usize { r.add(1000.0 / f, 3.0); } } r.judge() };
        let (hard, still) = walk(&[84.0, 82.0, 85.0, 70.0, 83.0, 84.0, 72.0, 85.0, 83.0, 84.0]);
        assert!((hard - 71.0).abs() < 2.0 && !still, "{hard} {still}");
        assert!(walk(&[80.0; 12]).1 && walk(&[80.0; 3]) == (0.0, false));
        // The average is above the goal, the heavy places are not.
        let s = Shot { hard: 66.0, ..shot(76.0, Some(97.0)) };
        assert!(matches!(need(&s, 74.0), Need::Card(n) if n > 1.1) && s.pace() == 66.0);
        let p = crimson(doc("r.xml", PRESET.as_bytes()), true);
        let base: Vec<usize> = p.ladders.iter().map(|l| l.at).collect();
        let at = ready(&p.ladders, Some((&s, &base)), 74.0, Some(Goal::Screen), 1.0, None);
        assert!(expected(&p.ladders, &s, &base, &at, 1.0) * 66.0 / 76.0 >= 74.0);
    }
    #[test]
    fn measured_costs_decide_what_is_lowered() {
        let mut p = crimson(doc("m.xml", PRESET.as_bytes()), true);
        let set = |p: &mut Profile, n: &str, c: &[(&str, f32)]| p.ladders.iter_mut().find(|l| l.name == n).unwrap().learn(&c.iter().map(|x| (x.0.to_string(), x.1)).collect::<Vec<_>>());
        let s = Shot { hard: 64.0, ..shot(70.0, Some(98.0)) };
        assert!(!learned(&p.ladders) && solve(&p.ladders, &s, 74.0, Goal::Speed, 1.0).is_none());
        // Here the fog is dear and the shadows are free, unlike in the table.
        set(&mut p, "Shadows", &[("Ultra", 0.0), ("High", 0.0)]);
        set(&mut p, "Volumetric fog", &[("Ultra", 0.12), ("High", 0.10)]);
        set(&mut p, "Lighting", &[("Ultra", 0.0), ("High", 0.0)]);
        let at = solve(&p.ladders, &s, 74.0, Goal::Screen, 1.0).unwrap();
        let to = |n: &str| { let i = p.ladders.iter().position(|l| l.name == n).unwrap(); p.ladders[i].steps[at[i]].label.clone() };
        assert!(to("Volumetric fog") != "Ultra" && ["Ultra", "Cinematic"].contains(&to("Shadows").as_str()) && to("Upscaling") == "Quality", "{at:?}");
        // The full resolution is taken as soon as the other settings can carry it, and the lowest one only in need.
        let res = |fps: f32| { let p = unreal_doc("3"); let s = Shot { hard: fps * 0.95, ..shot(fps, Some(98.0)) }; let at = solve(&p.ladders, &s, 74.0, Goal::Screen, 1.0).unwrap(); let i = p.ladders.iter().position(|l| l.kind == Kind::Upscale).unwrap(); (at[i], at.iter().zip(&p.ladders).all(|(a, l)| *a >= l.floor)) };
        assert_eq!([res(100.0), res(58.0)], [(4, true); 2]);
        assert!(res(42.0).0 < 4 && res(42.0).0 > 0 && res(15.0).0 == 0, "{:?} {:?}", res(42.0), res(15.0));
        // Two steps measured at once are spread over both.
        let l = p.ladders.iter().find(|l| l.name == "Water").unwrap();
        let c = l.split(2, 4, 0.19);
        assert!(c.len() == 2 && (c.iter().map(|x| 1.0 - x.1).product::<f32>() - 0.81).abs() < 0.001 && c[0].0 == "High");
    }
    #[test]
    fn unknown_settings_join_the_list() {
        let text = PRESET.replace("\t\t</EngineOptionResolution>\n", "\t\t</EngineOptionResolution>\n\t\t<EngineOptionGraphics Name=\"g\">\n\t\t\t<OptionBool Name=\"_useContactShadows\" _value=\"True\"/>\n\t\t\t<OptionFloat Name=\"_mouseSensitivity\" _value=\"0.5\"/>\n\t\t</EngineOptionGraphics>\n");
        let mut p = crimson(doc("f.xml", text.as_bytes()), true);
        assert_eq!(p.others(), [("@_value".to_string(), "_useContactShadows".to_string(), "True".to_string())]);
        let f = Found { group: "@_value".into(), key: "_useContactShadows".into(), low: "False".into(), high: "True".into(), cost: 0.08 };
        let n = p.ladders.len();
        p.add_found(&[f.clone(), f, Found { group: "@_value".into(), key: "_gone".into(), low: "1".into(), high: "2".into(), cost: 0.1 }]);
        let l = p.ladders.last().unwrap();
        assert!(p.ladders.len() == n + 1 && l.name == "Contact shadows" && l.kind == Kind::Shadows && l.measured() && l.steps[l.at].label == "On" && p.others().is_empty());
        assert_eq!([key_name("bUseRayTracing"), key_name("r.Lumen.HardwareRayTracing"), key_name("_hairQualityLevelSelect"), key_name("sg.FoliageQuality")], ["Ray tracing", "Hardware ray tracing", "Hair", "Foliage"]);
        // The Unreal file as well, and only what could be a graphics setting.
        let u = unreal(doc("GameUserSettings.ini", b"[ScalabilityGroups]\r\nsg.ShadowQuality=3\r\n[/Script/Game.Settings]\r\nbUseNanite=True\r\nMasterVolume=0.8\r\nResolutionSizeX=1920\r\n"));
        assert_eq!(u.unwrap().others(), [("/Script/Game.Settings".to_string(), "bUseNanite".to_string(), "True".to_string())]);
    }
    #[test]
    fn a_switch_is_written_and_taken_out_again() {
        let text = "<A>\n<EngineOptionGraphics Name=\"g\" Template=\"/OS_M_Windows::Ultra.engineoptiongraphics\">\n</EngineOptionGraphics>\n</A>";
        let mut d = doc("s.xml", text.as_bytes());
        assert!(d.set("@_value", "_enableRaytracing", "False"));
        assert!(d.text.contains("<OptionBool Name=\"_enableRaytracing\" _value=\"False\"/>"));
        assert!(d.drop_line("_enableRaytracing") && d.text == text && !d.set("@_value", "_other", "False"));
    }
    /// Taken from the game itself: Ultra picked after a mix of values, then Ray Reconstruction turned on.
    #[test]
    fn a_preset_for_the_graphics_part_alone_is_read() {
        let head = "<EngineOptionSave ReflectObjectXMLDataVersion=\"9\" _selectPreset=\"Custom\">\n\t<EngineOption Name=\"_option\" Template=\"/OS_M_Windows::Default.engineoption\">\n\t\t<EngineOptionVideo Name=\"_videoOption\">";
        let mid = "\n\t\t</EngineOptionVideo>\n\t\t<EngineOptionResolution Name=\"_resolutionOption\">\n\t\t</EngineOptionResolution>\n\t\t<EngineOptionGraphics Name=\"_graphicsOption\" Template=\"/OS_M_Windows::Ultra.engineoptiongraphics\"";
        let tail = "\n\t</EngineOption>\n</EngineOptionSave>\n";
        let off = format!("{head}{mid}/>{tail}");
        let on = format!("{head}\n\t\t\t<OptionBool Name=\"_enableRayReconstruction\" _value=\"True\"/>{mid}>\n\t\t\t<EnumSelectQualityLevel Name=\"_lightingQualityLevelSelect\" _select=\"Maximum\"/>\n\t\t</EngineOptionGraphics>{tail}");
        let (p, q) = (crimson(doc("g1.xml", off.as_bytes()), true), crimson(doc("g2.xml", on.as_bytes()), true));
        let level = |p: &Profile, n: &str| p.ladders.iter().find(|l| l.name == n && l.sure).map(|l| l.steps[l.at].label.clone()).unwrap();
        assert_eq!(["Lighting", "Shadows", "Ray Reconstruction"].map(|n| level(&p, n)), ["Ultra", "Ultra", "Off"]);
        assert_eq!(["Lighting", "Shadows", "Ray Reconstruction"].map(|n| level(&q, n)), ["Maximum", "Ultra", "On"]);
        // Every listed change can be written, and nothing is said about what is already off.
        let (at, _) = choose(&p.ladders, &shot(54.0, Some(98.0)), 74.0, 1.0);
        let c = p.changes(&at, &BTreeMap::new());
        assert!(c.len() >= 2 && c.iter().all(|c| !c.edits.is_empty() && c.name != "Ray Reconstruction"), "{c:?}");
        let mut d = p.doc.clone();
        for e in c.iter().flat_map(|c| &c.edits) { assert!(d.set(&e.group, &e.key, &e.new)); }
        let r = crimson(d.clone(), true);
        for (l, a) in p.ladders.iter().zip(&at) { assert_eq!(level(&r, &l.name), l.steps[*a].label, "{}", l.name); }
        // The lines go away again, and a line the game has dropped can come back.
        for e in c.iter().flat_map(|c| &c.edits) { assert!(d.drop_line(&e.key)); }
        assert!(crimson(d.clone(), true).ladders.iter().zip(&p.ladders).all(|(a, b)| a.at == b.at));
        assert!(d.set("@_value", RECONSTRUCTION, "True") && level(&crimson(d, true), "Ray Reconstruction") == "On");
        // Noticed when it was picked after the list was made.
        let mix = crimson(doc("g3.xml", CRIMSON.replace("Cinematic", "Medium").as_bytes()), true);
        assert!(p.raised(&mix.places(), &[]).contains(&"_lightingQualityLevelSelect".to_string()) && q.raised(&p.places(), &[]).contains(&RECONSTRUCTION.to_string()));
    }
    #[test]
    fn a_file_held_for_a_moment_is_still_saved() {
        use std::os::windows::fs::OpenOptionsExt;
        let mut d = doc("h.xml", CRIMSON.as_bytes());
        d.path = std::env::temp_dir().join(format!("vanta-hold-{}.xml", std::process::id()));
        fs::write(&d.path, "x").unwrap();
        let hold = fs::OpenOptions::new().read(true).share_mode(0).open(&d.path).unwrap();
        let t = std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_millis(400)); drop(hold); });
        d.save().unwrap();
        t.join().unwrap();
        assert_eq!(fs::read(&d.path).unwrap(), CRIMSON.as_bytes());
        fs::remove_file(&d.path).unwrap();
    }
    /// The game saved a preset only after the list was made.
    #[test]
    fn an_old_file_is_noticed() {
        let old = crimson(doc("o.xml", CRIMSON.as_bytes()), true);
        let new = crimson(doc("n.xml", PRESET.as_bytes()), true);
        let at = |n: &str| (n.to_string(), 2usize);
        assert_eq!(read_text(&new.reading(), 2), "Preset Ultra, Upscaling Quality");
        assert!(read_text(&old.reading(), 2) == "Lighting Cinematic, Shadows Medium" && !old.reading().iter().any(|r| r.0 == "Water"));
        assert!(new.raised(&old.places(), &[]).contains(&"_shadowQualityLevelSelect".to_string()));
        assert!(old.raised(&old.places(), &[]).is_empty() && old.raised(&new.places(), &[at("_lightingQualityLevelSelect")]).iter().all(|r| r != "_shadowQualityLevelSelect"));
        // Doing what the list says is no surprise, and lowering more than it says is fine too.
        let low = crimson(doc("l.xml", CRIMSON.replace("\"Cinematic\"", "\"Low\"").as_bytes()), true);
        assert!(low.raised(&old.places(), &[at("_lightingQualityLevelSelect")]).is_empty());
        assert!(old.raised(&low.places(), &[("_lightingQualityLevelSelect".into(), 5), ("_postProcessingQualityLevelSelect".into(), 5)]).is_empty());
        // Undo has to bring back what was in the file at the end, not what the list was made from.
        let c = old.changes(&old.ladders.iter().map(|l| if l.name == "Lighting" { 2 } else { l.at }).collect::<Vec<_>>(), &BTreeMap::new());
        let f = low.fresh(c.clone());
        assert_eq!((c[0].from.as_str(), f[0].from.as_str(), f[0].edits[0].old.as_str(), f[0].to.as_str()), ("Cinematic", "Low", "Low", "Medium"));
    }
    #[test]
    fn advice_for_a_slow_game_never_raises() {
        for f in [30.0, 45.0, 55.0, 65.0] { for t in guide(&shot(f, Some(99.0)), 75.0, true) { assert!(["or lower", "or faster", "Off", "Low"].iter().any(|k| t.value.contains(k)), "{} {}", t.name, t.value); } }
    }
    fn unreal_doc(v: &str) -> Profile { unreal(doc("GameUserSettings.ini", format!("[ScalabilityGroups]\nsg.ResolutionQuality=100\nsg.ViewDistanceQuality={v}\nsg.ShadowQuality={v}\nsg.GlobalIlluminationQuality={v}\nsg.ReflectionQuality={v}\nsg.PostProcessQuality={v}\nsg.TextureQuality={v}\nsg.EffectsQuality={v}\nsg.FoliageQuality={v}\n\n[/Script/Engine.GameUserSettings]\nFrameRateLimit=30.000000\n").as_bytes())).unwrap() }
    fn shot(fps: f32, gpu: Option<f32>) -> Shot { Shot { fps, low1: fps * 0.8, cpu: 40.0, core: 70.0, gpu, vram: Some(5.0), vram_total: Some(12.0), ..Default::default() } }

    #[test]
    fn slow_games_get_lighter_and_fast_ones_prettier() {
        let p = unreal_doc("3");
        let (at, gain) = choose(&p.ladders, &shot(45.0, Some(98.0)), 74.0, 1.0);
        assert!(gain * 45.0 >= 74.0, "{gain}");
        let named = |n: &str| p.ladders.iter().position(|l| l.name == n).unwrap();
        // Textures cost no speed, so they stay.
        assert_eq!(at[named("Textures")], 3);
        assert!(at.iter().zip(&p.ladders).all(|(a, l)| *a >= l.floor && *a <= l.at));
        let q = unreal_doc("1");
        let (up, gain) = choose(&q.ladders, &shot(74.0, Some(40.0)), 74.0, 1.0);
        assert!(up.iter().zip(&q.ladders).all(|(a, l)| *a >= l.at) && up.iter().sum::<usize>() > q.ladders.iter().map(|l| l.at).sum());
        // The room is used, not overdrawn.
        assert!(74.0 * 95.0 / 40.0 * gain >= 74.0, "{gain}");
        // Without a reading of the card there is no telling, so nothing goes up.
        assert_eq!(choose(&q.ladders, &shot(74.0, None), 74.0, 1.0).0, q.ladders.iter().map(|l| l.at).collect::<Vec<_>>());
    }
    #[test]
    fn a_slow_processor_is_helped_where_it_works() {
        let p = unreal_doc("3");
        let s = Shot { cpu: 90.0, core: 99.0, ..shot(50.0, Some(60.0)) };
        assert!(matches!(need(&s, 74.0), Need::Processor(_)));
        let at = choose(&p.ladders, &s, 74.0, 1.0).0;
        let of = |n: &str| at[p.ladders.iter().position(|l| l.name == n).unwrap()];
        assert!(of("View distance") < 3 && of("Reflections") == 3 && of("Render resolution") == 4);
    }
    #[test]
    fn full_video_memory_lowers_textures() {
        let p = unreal_doc("3");
        let s = Shot { vram: Some(7.9), vram_total: Some(8.0), ..shot(74.0, Some(90.0)) };
        assert_eq!(choose(&p.ladders, &s, 74.0, 1.0).0[p.ladders.iter().position(|l| l.name == "Textures").unwrap()], 2);
    }
    #[test]
    fn ready_setups_fit_their_goal() {
        let l = sample_profile("High", true).ladders;
        let base: Vec<usize> = l.iter().map(|x| x.at).collect();
        let s = Shot { fps: 70.0, low1: 56.0, cpu: 40.0, core: 60.0, gpu: Some(98.0), vram: Some(5.0), vram_total: Some(12.0), ..Default::default() };
        assert!((expected(&l, &s, &base, &base, 1.0) - 70.0).abs() < 0.1);
        let make = |g: Goal| { let at = ready(&l, Some((&s, &base)), g.fps(74.0, None), Some(g), 1.0, None); (expected(&l, &s, &base, &at, 1.0), at.iter().sum::<usize>(), at) };
        let (screen, speed, looks) = (make(Goal::Screen), make(Goal::Speed), make(Goal::Looks));
        assert!(screen.0 >= 74.0 && screen.0 < 90.0, "{screen:?}");
        assert!(speed.0 > screen.0 && speed.1 < screen.1, "{speed:?}");
        assert!(looks.0 >= 50.0 && looks.1 >= screen.1, "{looks:?}");
        // Without a session the order still holds.
        let blind = |g: Goal| ready(&l, None, 74.0, Some(g), 1.0, None).iter().sum::<usize>();
        assert!(blind(Goal::Speed) < blind(Goal::Screen) && blind(Goal::Screen) < blind(Goal::Looks));
        // An AI's list is only ever lowered to reach the goal.
        let top: Vec<usize> = l.iter().map(|x| x.steps.len() - 1).collect();
        let at = ready(&l, Some((&s, &base)), 74.0, None, 1.0, Some(&top));
        assert!(at.iter().zip(&top).all(|(a, t)| a <= t) && expected(&l, &s, &base, &at, 1.0) >= 74.0);
        // Speed nobody asked for goes back into the picture.
        let low: Vec<usize> = l.iter().map(|x| x.floor).collect();
        let up = refill(&l, &s, &base, low.clone(), 1.0, 80.0, &highest(&l, Some(&s), &base));
        assert!(up.iter().sum::<usize>() > low.iter().sum::<usize>() && expected(&l, &s, &base, &up, 1.0) >= 80.0);
        // A processor at its limit is not helped by a faster card.
        let c = Shot { gpu: Some(60.0), core: 99.0, ..s };
        let none: Vec<usize> = l.iter().map(|x| if x.kind.cost().1 > 0.0 { x.at } else { 0 }).collect();
        assert!((expected(&l, &c, &base, &none, 1.0) - 70.0).abs() < 0.1);
    }
    #[test]
    fn limits_and_targets() {
        let p = unreal_doc("2");
        let c = p.unlimit(74.0).unwrap();
        assert_eq!((c.to.as_str(), c.edits[0].new.as_str()), ("None", "0.000000"));
        assert!(p.unlimit(30.0).is_none());
        assert_eq!((target(Aim::Balanced, 74.0, None), target(Aim::Balanced, 165.0, None), target(Aim::Speed, 165.0, None), target(Aim::Looks, 165.0, None), target(Aim::Speed, 165.0, Some(60.0)), target(Aim::Balanced, 0.0, None)), (74.0, 100.0, 165.0, 60.0, 60.0, 60.0));
    }
    #[test]
    fn two_rounds_undo_to_the_start() {
        let e = |old: &str, new: &str| Edit { group: "g".into(), key: "k".into(), old: old.into(), new: new.into() };
        let c = |from: &str, to: &str| Change { name: "N".into(), from: from.into(), to: to.into(), menu: String::new(), why: String::new(), edits: vec![e(from, to)] };
        let j = join(vec![c("3", "2")], vec![c("2", "1")]);
        assert_eq!((j.len(), j[0].from.as_str(), j[0].to.as_str(), j[0].edits[0].old.as_str()), (1, "3", "1", "3"));
        assert!(join(vec![c("3", "2")], vec![c("2", "3")]).is_empty());
    }
    /// Reads the games on this PC, changes nothing: cargo test real_tune -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_tune_files() {
        let mut exes: Vec<String> = ["CrimsonDesert.exe", "RDR2.exe", "GTA5_Enhanced.exe", "GTA5.exe", "sekiro.exe"].map(String::from).into();
        exes.extend(std::env::var("VANTA_EXE").into_iter().flat_map(|v| v.split(';').map(String::from).collect::<Vec<_>>()));
        for e in fs::read_dir(env("LOCALAPPDATA")).unwrap().flatten().filter(|e| e.path().join(r"Saved\Config").is_dir()) { exes.push(format!(r"X:\{}\Binaries\Win64\x.exe", e.file_name().to_string_lossy())); }
        for exe in exes {
            let Some(p) = profile(&exe, true) else { println!("-- {exe}: not known"); continue };
            let before = fs::read(&p.doc.path).unwrap();
            assert_eq!(p.doc.bytes(), before, "{exe} would not be kept as it is");
            println!("== {} {exe}\n   now: {}", p.title, p.ladders.iter().map(|l| format!("{} {}", l.name, l.steps[l.at].label)).collect::<Vec<_>>().join(", "));
            for (n, s) in [("slow", shot(48.0, Some(98.0))), ("fast", shot(74.0, Some(45.0)))] {
                let t = target(Aim::Balanced, 74.0, p.cap);
                let (at, gain) = choose(&p.ladders, &s, t, 1.0);
                let ch = p.changes(&at, &BTreeMap::new());
                println!("   {n}: x{gain:.2} {}", ch.iter().map(|c| format!("{} {}>{}", c.name, c.from, c.to)).collect::<Vec<_>>().join(", "));
                // On a copy: write, read back, undo.
                let mut d = p.doc.clone();
                for c in &ch { for e in &c.edits { assert!(d.set(&e.group, &e.key, &e.new) && d.get(&e.group, &e.key) == Some(&e.new)); } }
                for c in &ch { for e in &c.edits { assert!(d.set(&e.group, &e.key, &e.old)); } }
                assert_eq!(d.bytes(), before);
            }
        }
    }
}
