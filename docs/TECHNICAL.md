# How Vanta works

Notes for people who want to build or change Vanta. For installing and using it, see the [README](../README.md).

## Build

Needs Rust with the MSVC toolchain, plus `ffmpeg.exe`, `PresentMon.exe`, `IntelMSR.bin` and `AMDFamily17.bin` in `tools/`.

```
cargo test
cargo build --release
```

Then make the installer with `target\release\vanta.exe --pack VantaSetup.exe`. It is Vanta itself with the packed `tools` folder attached (`setup.rs`, `ui/setup.rs`). The Windows SDK is needed for the icon (`build.rs`).

- FFmpeg: [BtbN LGPL build](https://github.com/BtbN/FFmpeg-Builds), version 8.1. Newer builds need NVIDIA driver 610 or later.
- PresentMon: 2.6.1 console build from [GameTechDev](https://github.com/GameTechDev/PresentMon).

The two programs are not in this repository because of their size. After installing a release they are in `%LOCALAPPDATA%\Programs\Vanta\tools`.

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

Versions are kept with git: one commit per change, and a tag (`v5`, `v6`) for each installed version. `git switch --detach v5` shows an old one, `git switch main` returns.

Galaxy starts games that were added to it by hand with `GalaxyClient.exe /command=runGame /gameId=generic_<number>`. The number alone does not work.

The window does not use OpenGL or any other graphics card drawing, because those windows flickered. `ui/raster.rs` draws the egui shapes on the processor and `ui/window.rs` copies only the changed part to the screen.

`VANTA_FRONT` names a file with a process number and a frame time in milliseconds. Together with `VANTA_SNAP` and `VANTA_DATA` it stands in for a game in front, so tuning can be tested without one.

## Tuning

- `src/tune.rs` holds everything that can be tested without a game: reading and writing settings files, the list of allowed values per setting (a "ladder"), the choice of settings, records and undo.
- `src/tuner.rs` runs the steps: measure, plan, wait for the game to close, write, start again, measure again. It also finds guides and reads AI answers.
- A settings file is changed value by value and keeps its encoding and line ends. A setting whose present value is on no ladder is left alone. The original file is copied to `%APPDATA%\Vanta\tune` once, and `tune.json` keeps the old values for undo.
- The cost of each setting is a starting estimate per kind of setting. The second measurement corrects it, and one more round is offered if the goal was missed.
- An AI can only choose from the ladders. Any other value it names is dropped, or shown as advice for the game's menu.
- Free Gemini keys may not search the web, so Vanta reads up to three guides from Steam and sends them along. Keys with billing search by themselves.
- To add a game, write a function like `sekiro` and add its program name to `profile`. Only list values that the game itself writes.
- When the game is too slow, neither the rules nor an AI answer may raise a setting. Advice for unknown games says "or lower", because Vanta cannot see the present values. A second measurement that is more than 4 % slower ends in "got slower", with a button that restores the old file and restarts the game.
- `src/menu.rs` works a game's own menu: it captures the window, reads it with the text recognition of Windows (`Windows.Media.Ocr`), presses one key and reads again until the value fits. It stops when the game is no longer in front. Only games with a `menu` entry on their ladders use it (Crimson Desert, in English), and never with anti-cheat mode on. On the way to the settings it clicks only the words Settings, Options and Others, never anything else, because such menus also load saves. If it gets lost it asks the user to open the page and goes on from there. When something could not be set, `tune-menu.txt` and `tune-menu.png` in the data folder show what it saw; they stay on the PC. Its tests work a drawn menu through the real text recognition.
- Crimson Desert leaves out of its file every quality level that equals the default. Such a setting counts as unknown: it is set in the menu, where its value can be read, but not through the file.
- `--tune-panel` opens ChatGPT with the question. While it is open, it looks at newly copied text, takes it over if it has the form of an answer, and closes itself.
- The test `real_tune_files` reads the games on your PC without changing them: `cargo test real_tune -- --ignored --nocapture`. Set `VANTA_EXE` to add program files, separated by `;`.
