# Vanta

A light gaming mode for Windows, written in Rust. One button gets your PC ready for a game and puts everything back when you stop playing. Vanta also gathers your games in one place, shows FPS and temperatures, saves replays and lets you ask for help without leaving the game.

It waits in the tray and uses next to nothing while it does: about 3 MB of memory after Windows starts and 0.04 % of one processor core.

![Home](docs/home.png)

## What it does

- **Gaming mode.** Closes the apps you choose, pauses Windows services you choose, switches to the high performance power plan and tunes the network. When you stop, it reopens the apps and restores every setting, even after a crash.
- **Your games together.** Finds games from Steam, Epic, GOG Galaxy and others, and takes any game you add by hand. Artwork is fetched for you.
- **A page for every game.** Description, pictures, trailers, critic score, average play time, price and your own play time.
- **FPS history and stutters.** Each game shows its FPS over time, with a mark where the graphics driver, the game or its settings changed. For every stutter Vanta notes what was going on, such as another program using the processor or full video memory.
- **Graphics setups.** Pick a ready-made setup for your screen's speed, for the highest FPS or for the best picture. The one minute test in the game fills them in, and they stay until you test again. Or change any value yourself, save your own setups, or ask Gemini for an AI preset. Using one setup never changes another. If you test while the AI preset is in use, the test improves that preset. In games whose settings file Vanta does not know, the AI lists what to set in the menu.
- **Save backups.** Copies a game's saves when it closes, keeps the last few and puts one back when you ask.
- **Storage.** See how much room every game takes on each drive, and uninstall what you no longer play.
- **Controller.** Move through Vanta with an Xbox controller and feel a short vibration when gaming mode turns on or a replay is saved.
- **Play time history.** Adds up hours from Steam, GOG Galaxy, Epic (after you sign in there) and Vanta itself.
- **Overlay.** FPS, 1 % low, processor and graphics load, temperatures, input delay and ping. Three styles, any corner.
- **Benchmarks and reports.** Records each session and tells you what holds your FPS back.
- **Tune a game.** Measures a minute of play, also in the slowest places you pass, finds what holds the game back and picks the graphics settings that look best at a steady speed on your PC. A list over the game shows what to set in the game's own menu. For known games Vanta ticks off what you have set, or changes the settings file itself and restarts the game, after you agree. It can undo that. Tuning goes on in rounds until the game holds your screen's speed or going lower would cost the good looks. If the game gets slower, Vanta says so and offers the old settings back. It remembers what the changes really brought in each game, so later estimates fit your PC, and it warns you when an update has changed a game's settings file. It keeps the full resolution first and uses DLSS or other upscaling only when good-looking settings alone do not reach the goal. **Learn costs** goes further: you change a few settings one by one in the game's menu, and Vanta measures what each really costs on your PC. It then lowers only what gains speed, leaves free settings high, and adds settings it did not know to the list. A picture from before and one from after sit side by side with a line to drag. **Tune with AI** also reads player guides and asks Gemini or ChatGPT.
- **Instant replay.** One key saves the last 30 seconds, with your microphone in a separate file.
- **Help beside the game.** Ask Gemini (with your own free key), ChatGPT or YouTube in a slim panel. Vanta can add a screenshot of the game.
- **Phone remote.** Control gaming mode, media, the mouse and apps from your phone's browser on the same Wi-Fi. Nothing to install on the phone.
- **Account, if you want one.** Your play time follows you to other computers, and you can take over the settings of another PC. Vanta works without it.
- **Anti-cheat aware.** In games known to use anti-cheat, Vanta does not draw through RTSS and the phone cannot move the mouse or type.

## Pictures

| Games | Game page |
| --- | --- |
| ![Games](docs/games.png) | ![Game page](docs/game-page.png) |

| Overlay | Gaming mode options |
| --- | --- |
| ![Overlay](docs/overlay.png) | ![Gaming mode options](docs/gaming-mode.png) |

![Tune](docs/tune.png)

![Account](docs/account.png)

The play times in these pictures are made up. Game artwork belongs to its owners.

## Installation

You need 64-bit Windows 10 or 11.

1. Download `VantaSetup.exe` from the [latest release](../../releases/latest).
2. Open it, choose whether Vanta starts with Windows, and press **Install**. It is installed for your user and added to the Start menu. No administrator rights are needed.
3. In Vanta, press **Finish setup** once. Windows asks for permission one time. This step is needed for FPS, processor temperature, pausing services and the phone remote. The rest works without it.

Windows may show "Windows protected your PC", because Vanta is not signed with a paid certificate. Choose **More info**, then **Run anyway**, if you trust the download.

When a newer version is out, an **Update** button appears at the top of Vanta. It downloads the installer from this page, checks it and installs it. Version 12 and older cannot do this yet: open the newer `VantaSetup.exe` once. Your settings stay. `VantaSetup.exe --quiet` does it without a window.

To remove Vanta, open Windows Settings, Apps. Settings, reports and clips are kept in `%APPDATA%\Vanta` and `Videos\Vanta`; delete those folders if you do not want them.

### Good to know

- For AMD and Intel cards, Vanta reads load and video memory from Windows. For their temperature and clock speed, keep MSI Afterburner running. Only NVIDIA cards have been tested.
- Tuning changes the settings file of Crimson Desert, Red Dead Redemption 2, GTA V (both versions), Sekiro, The Witcher 3 and many Unreal Engine games. Other games, and most games with anti-cheat, get a list to set by hand.
- The best settings are the best for the scene that was measured. A heavier place in the game can run slower.
- Vanta has been tested on one Windows 10 PC with an NVIDIA card so far. Reports from other computers are welcome under [Issues](../../issues).

## Hotkeys

| Key | Action |
| --- | --- |
| Alt+F7 | Tune the running game, then the next step shown on the card |
| Alt+F5 | While the tuning card offers it: let Vanta set the list in the settings file and restart the game |
| Alt+Shift+F5 | After a slower result: put the old settings back and restart the game |
| Alt+F6 | Hide the tuning card |
| Ctrl+Alt+F7 | Learn costs: measure what each setting costs in the running game |
| Alt+F8 | Start or stop a benchmark |
| Alt+F9 | Show or hide the overlay |
| Alt+F10 | Save the last 30 seconds |
| Alt+F11 | Open the help panel |

If another program already holds one of these, Vanta moves it to a free combination. Settings, Hotkeys shows and changes them.

## What it uses

Measured on a PC with a 12-thread processor. Percentages are of one core.

| Situation | Processor | Memory (private) |
| --- | --- | --- |
| In the tray, window not opened yet | 0.04 % | 3 MB |
| In the tray, after the window was opened or a game was played | 0.04 % | 18 MB |
| Window open behind other windows | 0.4 to 1 % | 40 MB |

The one-time setup adds a small helper that uses about 5 MB. Vanta takes about 160 MB on disk, most of it FFmpeg, plus artwork.

## Privacy

Settings, reports, clips and copies of your saves stay on your PC. Vanta has no ads and no usage tracking. It asks GitHub once a day for the newest version number, which you can turn off. It contacts game stores and Wikipedia for artwork and facts, and an AI service only when you ask something. Tune with AI and Ask AI on a game's page send the game's name, its graphics settings, your FPS and the names of your graphics card and processor to Google, and look up guides on Steam. If you create an account, your user name, e-mail, play times and a copy of your settings are kept in Google Firebase, readable only by you and the project's owner. You can delete the account in Vanta.

## Build it yourself

See [docs/TECHNICAL.md](docs/TECHNICAL.md).

## Thanks to

[egui](https://github.com/emilk/egui), [FFmpeg](https://ffmpeg.org), [PresentMon](https://github.com/GameTechDev/PresentMon) and [PawnIO](https://pawnio.eu). Their licences are in `tools`, those of the fonts in `assets/OFL.txt`.
