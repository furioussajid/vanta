//! Game controllers: which buttons are held, and short vibrations.
//! Uses XInput, the part of Windows that Xbox controllers and most others work through.
use std::{sync::{OnceLock, atomic::{AtomicU32, Ordering::Relaxed}, mpsc::{Sender, channel}}, thread, time::Duration};
use windows_sys::Win32::UI::Input::XboxController::*;

/// What a vibration stands for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Buzz { /// Gaming mode on: a hit that rolls out.
    On, /// Gaming mode off: two soft taps, falling.
    Off, /// The marking moved to something else.
    Move, /// Something was pressed.
    Press, /// Another page.
    Page, /// A replay is safe.
    Saved }

/// Strength of the heavy and the light motor from 0 to 1, and for how many milliseconds.
fn shape(b: Buzz) -> &'static [(f32, f32, u64)] {
    match b {
        Buzz::On => &[(1.0, 0.7, 110), (0.0, 0.0, 45), (0.75, 0.45, 120), (0.45, 0.25, 130), (0.2, 0.1, 150)],
        Buzz::Off => &[(0.45, 0.2, 70), (0.0, 0.0, 70), (0.22, 0.1, 90)],
        Buzz::Move => &[(0.0, 0.32, 14)],
        Buzz::Press => &[(0.35, 0.45, 32)],
        Buzz::Page => &[(0.22, 0.35, 26)],
        Buzz::Saved => &[(0.0, 0.55, 45), (0.0, 0.0, 60), (0.0, 0.55, 45)],
    }
}

/// The controller in use, or 4 when none has been touched yet.
static ACTIVE: AtomicU32 = AtomicU32::new(4);
/// Tests must not shake a real controller. They read what would have happened from a file instead.
fn hidden() -> Option<std::path::PathBuf> { std::env::var_os("VANTA_SNAP").map(|mut f| { f.push(".buzz"); f.into() }) }

fn set(a: f32, b: f32) {
    let v = XINPUT_VIBRATION { wLeftMotorSpeed: (a.clamp(0.0, 1.0) * 65535.0) as u16, wRightMotorSpeed: (b.clamp(0.0, 1.0) * 65535.0) as u16 };
    let one = ACTIVE.load(Relaxed);
    for i in 0..4 { if one > 3 || one == i { unsafe { XInputSetState(i, &v) }; } }
}

/// Plays a vibration without waiting for it. `level` is the strength from the settings.
pub fn buzz(b: Buzz, level: f32) {
    if level <= 0.0 { return; }
    if let Some(f) = hidden() { use std::io::Write; if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(f) { let _ = writeln!(f, "{b:?}"); } return; }
    static TO: OnceLock<Sender<(Buzz, f32)>> = OnceLock::new();
    let _ = TO.get_or_init(|| {
        let (tx, rx) = channel::<(Buzz, f32)>();
        thread::spawn(move || while let Ok(mut now) = rx.recv() {
            'next: loop {
                for &(a, b, ms) in shape(now.0) {
                    set(a * now.1, b * now.1);
                    // Something newer takes over at once, except that a small tick never cuts off a large one.
                    match rx.recv_timeout(Duration::from_millis(ms)) { Ok(n) if !matches!(n.0, Buzz::Move | Buzz::Press) || matches!(now.0, Buzz::Move) => { now = n; continue 'next; } Ok(_) => thread::sleep(Duration::from_millis(ms / 2)), Err(_) => {} }
                }
                break;
            }
            set(0.0, 0.0);
        });
        tx
    }).send((b, level));
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Held { pub buttons: u16, /// Left stick, right is +x and down is +y.
    pub left: (f32, f32), /// Right stick up and down, down is +.
    pub scroll: f32, pub triggers: (bool, bool) }
pub const UP: u16 = XINPUT_GAMEPAD_DPAD_UP;
pub const DOWN: u16 = XINPUT_GAMEPAD_DPAD_DOWN;
pub const LEFT: u16 = XINPUT_GAMEPAD_DPAD_LEFT;
pub const RIGHT: u16 = XINPUT_GAMEPAD_DPAD_RIGHT;
pub const A: u16 = XINPUT_GAMEPAD_A;
pub const B: u16 = XINPUT_GAMEPAD_B;
pub const Y: u16 = XINPUT_GAMEPAD_Y;
pub const LB: u16 = XINPUT_GAMEPAD_LEFT_SHOULDER;
pub const RB: u16 = XINPUT_GAMEPAD_RIGHT_SHOULDER;

/// A stick that rests is never quite in the middle.
fn axis(v: i16) -> f32 { let x = v as f32 / 32767.0; if x.abs() < 0.28 { 0.0 } else { (x - 0.28 * x.signum()) / 0.72 } }

fn one(i: u32) -> Option<Held> {
    let mut s: XINPUT_STATE = unsafe { std::mem::zeroed() };
    if unsafe { XInputGetState(i, &mut s) } != 0 { return None; }
    let g = s.Gamepad;
    Some(Held { buttons: g.wButtons, left: (axis(g.sThumbLX), -axis(g.sThumbLY)), scroll: -axis(g.sThumbRY), triggers: (g.bLeftTrigger > 90, g.bRightTrigger > 90) })
}
/// The connected controllers. Asking for an empty place is slow, so this is not for every moment.
pub fn connected() -> Vec<u32> { if hidden().is_some() { vec![0] } else { (0..4).filter(|&i| one(i).is_some()).collect() } }
/// The first of these that is being used, or one at rest. None when they are all gone.
pub fn read(all: &[u32]) -> Option<Held> {
    if let Some(f) = hidden() { return Some(Held { buttons: std::fs::read_to_string(f.with_extension("pad")).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0), ..Default::default() }); }
    let v: Vec<(u32, Held)> = all.iter().filter_map(|&i| Some((i, one(i)?))).collect();
    if let Some((i, h)) = v.iter().find(|x| x.1 != Held::default()) { ACTIVE.store(*i, Relaxed); return Some(*h); }
    v.first().map(|x| x.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vibrations_are_short_and_sticks_rest() {
        for b in [Buzz::On, Buzz::Off, Buzz::Move, Buzz::Press, Buzz::Page, Buzz::Saved] { assert!(shape(b).iter().map(|s| s.2).sum::<u64>() < 700 && shape(b).iter().all(|s| s.0 <= 1.0 && s.1 <= 1.0)); }
        assert!(axis(5000) == 0.0 && axis(-8000) == 0.0 && axis(32767) > 0.99 && axis(-32768) < -0.99);
    }
}
