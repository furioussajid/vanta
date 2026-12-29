// No console window; the app lives in the tray.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod analysis; mod assistant; mod cloud; mod config; mod core; mod epic; mod frames; mod gaming; mod helper; mod history; mod hitch; mod install; mod known; mod learn; mod library; mod network; mod overlay; mod pad; mod panel; mod replay; mod saves; mod sensors; mod server; mod setup; mod sound; mod state; mod tray; mod trend; mod tune; mod tuner; mod ui; mod update; mod views; mod win;

/// One program, three roles. The core stays small in the background, while the
/// window and the help panel are separate processes that free everything on close.
fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--ui") => ui::run(),
        Some("--help-panel") => panel::run(false),
        // The same panel, opened with the question about graphics settings already in ChatGPT.
        Some("--tune-panel") => panel::run(true),
        Some("--helper") => helper::run(),
        // Both need administrator rights and are started by the app itself.
        Some("--setup") => { let a: Vec<String> = std::env::args().collect(); if let (Some(u), Some(p)) = (a.get(2), a.get(3).and_then(|p| p.parse().ok())) { helper::setup(u, p); } }
        Some("--remove-setup") => helper::remove(),
        Some("--epic-sign-in") => epic::sign_in(),
        Some("--install") => install::run(std::env::args().nth(2).as_deref() == Some("--quiet")),
        Some("--uninstall") => install::remove(),
        // Makes the installer: this program with everything it needs attached to its end.
        Some("--pack") => if let Err(e) = setup::pack(&std::env::args().nth(2).unwrap_or("VantaSetup.exe".into())) { eprintln!("{e}"); std::process::exit(1); },
        None if setup::attached() => ui::setup::run(),
        Some("--quiet") if setup::attached() => if let Err(e) = setup::quietly(std::env::args().nth(2).as_deref() == Some("--show")) { eprintln!("{e}"); std::process::exit(1); },
        a => tray::run(a == Some("--background")),
    }
}
