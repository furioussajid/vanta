// No console window; the app lives in the tray.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod analysis; mod assistant; mod cloud; mod config; mod core; mod epic; mod frames; mod gaming; mod helper; mod history; mod install; mod library; mod network; mod overlay; mod panel; mod replay; mod sensors; mod server; mod sound; mod state; mod tray; mod ui; mod win;

/// One program, three roles. The core stays small in the background, while the
/// window and the help panel are separate processes that free everything on close.
fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--ui") => ui::run(),
        Some("--help-panel") => panel::run(),
        Some("--helper") => helper::run(),
        // Both need administrator rights and are started by the app itself.
        Some("--setup") => { let a: Vec<String> = std::env::args().collect(); if let (Some(u), Some(p)) = (a.get(2), a.get(3).and_then(|p| p.parse().ok())) { helper::setup(u, p); } }
        Some("--remove-setup") => helper::remove(),
        Some("--epic-sign-in") => epic::sign_in(),
        Some("--install") => install::run(std::env::args().nth(2).as_deref() == Some("--quiet")),
        Some("--uninstall") => install::remove(),
        a => tray::run(a == Some("--background")),
    }
}
