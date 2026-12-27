# Vanta

A light gaming mode for Windows, written in Rust. It lives in the tray.

## Install

Run `vanta.exe --install` from a folder that also holds `tools`, or use Settings, General, "Install on this PC". It copies Vanta to `%LOCALAPPDATA%\Programs\Vanta`, adds it to the Start menu and to Windows' list of apps, and needs no administrator rights. Running it again updates the installed copy. Remove Vanta in Windows Settings, Apps, or with `vanta.exe --uninstall`; settings, reports and clips are kept.

## Default hotkeys

| Key | Action |
| --- | --- |
| Alt+F8 | Start or stop a benchmark |
| Alt+F9 | Show or hide the overlay (closed at the start of each game unless set otherwise) |
| Alt+F10 | Save the last 30 seconds |
| Alt+F11 | Open the game help panel |

If another program already holds one of these, Vanta moves it to a free combination. Settings, Hotkeys shows the current ones.

## Build

Needs Rust with the MSVC toolchain, plus `ffmpeg.exe`, `PresentMon.exe`, `IntelMSR.bin` and `AMDFamily17.bin` in `tools/`.

    cargo test
    cargo build --release

Then copy `target/release/vanta.exe` next to a `tools` folder.

- FFmpeg: BtbN LGPL build, version 8.1. Newer builds need NVIDIA driver 610 or later.
- PresentMon: 2.6.1 console build from GameTechDev.

## How it is built

One program with several roles, so memory is only used while something is open:

- `vanta.exe`: tray, game detection, sensors, overlay, replay
- `vanta.exe --ui`: the main window
- `vanta.exe --helper`: runs as administrator after the one-time setup; reads CPU temperature and frame times, pauses services
- `vanta.exe --help-panel`: AI, ChatGPT and YouTube beside the game. The ChatGPT tab puts the question and game screenshot in the message box; you press send

Settings, reports and restore data are in `%APPDATA%\Vanta`. Clips go to `Videos\Vanta`.

Everything gaming mode changes is written to `restore.json` first. If the PC crashes, the next start puts it back.

Setup copies the helper to `C:\Program Files\Vanta`, adds the scheduled task "Vanta Helper" and a firewall rule for the phone port. Run `vanta.exe --remove-setup` as administrator to undo it.

The Games page lists the launchers the user chose (Epic, Steam and GOG Galaxy at first). Installed ones are found through the links they register with Windows (`library.rs`, `LAUNCHERS`); any other program can be added. Removed games stay installed and can be brought back from "Removed games".

Each game has its own start options: the game itself, a launcher, or another program, plus arguments. A launcher that knows the game starts it; Galaxy is matched by the program file set in it. Otherwise Vanta opens the launcher, waits for its window, then starts the game (`library::plan`).

Missing artwork is looked up by game name or store id at Epic, Steam, GOG and Wikipedia, and kept in `%APPDATA%\Vanta\art`. Pictures picked by hand end in `_own` and are used first.

Games has two tabs, Installed and Previously played, and a page for each game. `history.rs` adds up play time from three places: GOG Galaxy's database (`galaxy-2.0.db`, opened read-only with Windows' own SQLite), Steam's `localconfig.vdf`, and Vanta's own `played.json`. A session Galaxy counted is marked, so it is not added twice. Epic keeps play time only in the account: `epic.rs` reads it after the user signs in on Epic's own page. Without that, a time can be typed in under Options.

The page of a game (`ui/game.rs`) shows facts gathered by `ui/info.rs`: description, genres and pictures from GOG's game database, price, Metacritic score and trailers from Steam, average play time and player opinion from SteamSpy (estimates), and one or two sentences from Wikipedia. Answers are kept for two weeks in `info`, prices for three hours. Trailers play through FFmpeg (`ui/media.rs`); YouTube ones open in the browser.

Accounts (`cloud.rs`, `ui/account.rs`) use Google Firebase: Authentication for e-mail and password, Firestore for one record per computer at `users/<user>/computers/<computer>`. Each computer writes only its own record; `history.rs` adds the others up. Store and Galaxy times take the highest number, sessions are summed. Secrets, folders and games are left out of the saved settings (`LOCAL` in `config.rs`).

To switch accounts on, make a Firebase project with e-mail and password sign-in and a Firestore database, publish `cloud/firestore.rules` there, and put the project's id and web API key in `cloud/project.json`. Both are public values; the rules protect the data. To test without a project, run `firebase emulators:start --project demo-vanta --only auth,firestore` with those rules and set `VANTA_CLOUD_TEST=<auth port>,<firestore port>`, then `cargo test --release two_computers -- --ignored`.

To look at pages without a visible window, set `VANTA_SNAP` to a file: the window stays hidden and its picture is written there (width, height, then blue-green-red pixels).

Versions are kept with git: one commit per change, and a tag (`v1`, `v2`) for each installed version. `git switch --detach v1` shows an old one, `git switch main` returns.

Galaxy starts games that were added to it by hand with `GalaxyClient.exe /command=runGame /gameId=generic_<number>`. The number alone does not work.

The window does not use OpenGL or any other graphics card drawing, because those windows flickered. `ui/raster.rs` draws the egui shapes on the processor and `ui/window.rs` copies only the changed part to the screen.
