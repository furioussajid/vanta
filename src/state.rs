//! Live values shared by the overlay, the window and the phone page.
use crate::{network::Net, sensors::Hw, tuner::Tuning, update::Update};
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Live {
    pub hw: Hw,
    pub net: Net,
    pub fps: f32,
    pub low1: f32,
    pub latency: Option<f32>,
    pub frame_graph: Vec<f32>,
    pub frame_source: String,
    pub bottleneck: String,
    pub alert: Option<String>,
    pub game: Option<String>,
    pub gaming: bool,
    pub busy: bool,
    /// The admin helper is running and sending data.
    pub helper: bool,
    pub setting_up: bool,
    pub anti_cheat: bool,
    /// Hotkeys that another program already holds.
    pub taken: Vec<String>,
    pub replay: String,
    pub bench_left: Option<f32>,
    pub session_secs: f32,
    pub log: Vec<String>,
    pub notice: String,
    pub notice_id: u32,
    pub reports_rev: u32,
    pub clips_rev: u32,
    pub tune: Tuning,
    /// The game an AI is making a setup for, by id.
    pub asking: String,
    /// Why the last question to the AI brought nothing, and the game it was for.
    pub ask_error: String, pub ask_game: String,
    pub update: Update,
}
