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

The window does not use OpenGL or any other graphics card drawing, because those windows flickered. `ui/raster.rs` draws the egui shapes on the processor and `ui/window.rs` copies only the changed part to the screen. Only shapes that reach into the changed part become triangles. Rows of pixels are filled with SSE2, which every 64-bit processor has; tests compare that with the plain way. The window asks for a new picture only when something it shows has changed, and never more often than the screen refreshes.

`VANTA_FRONT` names a file with a process number, a frame time in milliseconds and, if wanted, the load of the graphics card in percent. A picture beside it with the ending `.jpg` stands in for the screen, and `VANTA_SECS` shortens the measurement. Together with `VANTA_SNAP` and `VANTA_DATA` it stands in for a game in front, so tuning can be tested without one.

## Updates, controller and storage

- `src/update.rs` asks GitHub for the latest release once a day. It takes only `VantaSetup.exe` from this repository, and only if its size and SHA-256 match what GitHub lists. A release must therefore be tagged `v<number>` with that number equal to the major version in `Cargo.toml`.
- `src/pad.rs` reads controllers through XInput and plays vibrations. `src/ui/pad.rs` turns buttons into steps and moves egui's focus to the nearest widget. Widgets that show by themselves that they are chosen call `own_mark`, so they get no second outline. It reads the controller only while the window is in front.
- `src/ui/storage.rs` adds up the files in each game's folder in the background and remembers the result for six hours in `sizes.json`. Uninstall never deletes files itself: it opens Steam's own dialog, or the uninstaller that Windows lists for exactly that folder, or shows the folder if there is none.
- In hidden tests, `<VANTA_SNAP>.pad` holds the pressed buttons as a number, `<VANTA_SNAP>.buzz` lists the vibrations, and `VANTA_UPDATE` is the port of a stand-in for GitHub.

## History, stutters, setups and saves

- `src/trend.rs` adds a line to `fps.json` after every session of a minute or more, with the driver version and a mark of the game's program file. Differences between two sessions become marks in the graph.
- `src/hitch.rs` watches frames while the game is in front. A frame counts as a stutter when it takes more than 25 ms and 2.5 times the usual. Once a second it asks Windows what each program used, and names the most likely cause. It is a likely cause, not a proof.
- `src/known.rs` keeps `known.json` (the measured share of the expected gain per game, and which settings the file had) and `setups.json`. After a game update, missing settings are reported. If the file has another form or lost a third of the settings, Vanta no longer writes to it until the file fits again or a new version of Vanta looks at it.
- Ready-made setups (`Goal` and `ready` in `src/tune.rs`) start from the best picture and take away what costs the most for the least until the goal is met; `refill` puts spare speed back into the picture. `known::base` holds the session they are worked out from: its speed, and its settings if they were the same at its start and end. Each is stored in `known.json` (`Ready`) once worked out, so a changed settings file does not change it. The tuning test stores the list it chose for its goal; a slower second measurement brings back what was measured before. Without any measurement the page asks for the test instead of guessing.
- `ai_setup` in `src/tuner.rs` asks Gemini for a whole list. Only values from the ladders count. A list that misses the goal by far is lowered, and one that is much faster than the goal is raised, with the reason shown on the setting.
- Hidden tests (`VANTA_SNAP`) can start only the stand-in `VantaDummy.exe`.
- `src/saves.rs` finds save folders by known games, by the rules of Unreal, Unity and Steam, and by name. The folder chosen on the game's page comes first. Copies are in `%APPDATA%\Vanta\saves`, up to 300 MB each. Before a copy is put back, the present saves are copied too.

## Tuning

- `src/tune.rs` holds everything that can be tested without a game: reading and writing settings files, the list of allowed values per setting (a "ladder"), the choice of settings, records and undo.
- `src/tuner.rs` runs the steps: measure, plan, wait for the game to close, write, start again, measure again. It also finds guides and reads AI answers.
- A settings file is changed value by value and keeps its encoding and line ends. A setting whose present value is on no ladder is left alone. The original file is copied to `%APPDATA%\Vanta\tune` once, and `tune.json` keeps the old values for undo.
- The cost of each setting is a starting estimate per kind of setting. The second measurement corrects it, and one more round is offered if the goal was missed.
- An AI can only choose from the ladders. Any other value it names is dropped, or shown as advice for the game's menu.
- Free Gemini keys may not search the web, so Vanta reads up to three guides from Steam and sends them along. Keys with billing search by themselves.
- To add a game, write a function like `sekiro` and add its program name to `profile`. Only list values that the game itself writes.
- `known.json` notes which setup was used last. A test in the game stores its list and result in the AI preset while that one is in use, and otherwise in the ready-made setup of the goal. A slower result puts back what was measured before.
- When the game is too slow, neither the rules nor an AI answer may raise a setting. Advice for unknown games says "or lower", because Vanta cannot see the present values. A second measurement that is more than 4 % slower ends in "got slower", with a button that restores the old file and restarts the game.
- The measurement is cut into 20 stretches (`Route` in `src/tune.rs`). The slowest fifth has to hold the goal, not only the average. Single hitches do not count for a stretch, and if all stretches are alike, Vanta says that the player hardly moved.
- `src/learn.rs` watches the settings file. In the guided test, when exactly one setting changes, it compares the six seconds before with six seconds after a short pause. A change does not count if the picture was not steady, the game was not in front or another change came too soon. Vanta then asks for the way back, which shows the same cost. Costs are kept in `known.json` for the present graphics card.
- `solve` works out the best picture that holds the goal, from measured costs or from the usual ones of each kind of setting, which each round corrects. `ready` tries the full resolution first, then each upscaling level, and takes the lowest level only when nothing else reaches the goal. An unknown line that changes together with the speed becomes a setting of that game (`Found`).
- `src/views.rs` keeps one picture from before and one from after in `%APPDATA%\Vanta\views`. Of several early pictures it takes the one most like the later picture.
- Vanta never works a game's menu itself. Versions 10 and 11 tried that with text recognition, clicked the wrong entries and got stuck, because every menu is different. The user sets the listed values; `tune_watch` reads the settings file while the list is shown and ticks off what the game has saved. If the file then holds higher values than the list was made from, and the list did not ask for them, the list and the measurement no longer fit: the card says so and asks to measure again (`tune_old`). Crimson Desert writes its file at the moment Apply is confirmed. It names a preset either for the whole file or only for `EngineOptionGraphics`, with single values as lines inside, and leaves out Ray Reconstruction while it is off. The card names the values that were read and when the game saved them. `%APPDATA%\Vanta\tune.log` notes each list, restart and slower result; it stays on the PC.
- Values set by hand are recorded for undo once the file shows them. If the file shows none of them after the second measurement, Vanta says so and does not suggest the same list again.
- Crimson Desert leaves out of its file every quality level that equals the default, and all of them when a preset such as Ultra is picked. Vanta then writes the levels out one by one in the form the game uses for its own mix (`spell_out`), and keeps the file from before for undo. A level that is unknown is only ever lowered, never raised.
- While a game restarts for tuning, gaming mode stays as it is (`held` in `monitor`) until the game is found again, at most four minutes. GOG Galaxy notices only every ten seconds that a game has closed and refuses to start it before that, so the start is repeated until the game runs.
- `--tune-panel` opens ChatGPT with the question. While it is open, it looks at newly copied text, takes it over if it has the form of an answer, and closes itself.
- The test `real_tune_files` reads the games on your PC without changing them: `cargo test real_tune -- --ignored --nocapture`. Set `VANTA_EXE` to add program files, separated by `;`.
