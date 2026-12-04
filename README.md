# Finals Replay

A lightweight auto-recorder and match reporter for THE FINALS. It stands in for a
replay system from your own point of view: every game you play is recorded, read
and turned into a report with the full footage, your elims, deaths, assists and
revives on a timeline, the whole lobby's scoreboard, and your ranked progress.

It runs in the tray and needs nothing from you during a game. If you'd like, it 
starts at Windows startup directly to the tray, and pops up into view after you've
played a match, ready to review. The detection doesn't care what quality you record
at, since it happens with the pre-processed frames while you're playing. The app 
records first and works out what happened as it goes.

Written in Rust on native Windows APIs. No Python, Node, ffmpeg or OCR models are bundled.

![Games list](docs/screenshots/dashboard.png)

## Features

- **Automatic recording.** Recording starts when THE FINALS is running and you 
  leave the main menu, it pauses in the menu, and it groups footage into one 
  report per game (all rounds of a tournament together).
- **Replay.** One timeline per round or for the whole game. Click any elim, death,
  assist or revive to jump just before it. "You" and "Team" views, a live feed,
  bookmarks, fullscreen with an overlay timeline, keyboard controls. Export a
  game as a single video file.
- **Stats.** Your numbers per round, combat/support/objective scores, team cash,
  and the full lobby: every team's players with E/A/D/R and scores, including
  leavers and backfillers with their join and leave times.
- **Accuracy checks.** Killfeed, popups and the death screen are read separately
  and merged. Each time you open the scoreboard, the app checks its own count
  against it and marks readings as confirmed, doubtful or missed. You can fix
  anything by hand, and saved games are rebuilt when the detection logic improves.
- **Ranked.** Placement, RS change (base plus performance bonus) and your rank
  score over time, read from the pre-game and results screens. From Diamond 1 up
  it shows where your RS places you on the public leaderboard, and Ruby when
  you're in the Top 500.
- **Any setup.** Works at any resolution, aspect ratio (16:9, 16:10, 21:9, 32:9,
  4:3) and HUD scale. The app reads the game's own display settings from the save
  file.
- **Light on the game.** Measured on my PC (RTX 3070 Ti, CPU-bound in
  game) it costs about 1 ms per frame in total, with no change to 1% lows. Settings 
  has a built-in overhead test if you want - I used it in testing and thought I'd 
  leave it in :)
- **Storage limit.** When footage goes over the limit, the oldest games lose their
  video first. Their reports and stats are kept.

![Replay of a ranked game](docs/screenshots/replay.png)

| Scoreboard under the replay | Stats |
|---|---|
| ![Replay with the scoreboard](docs/screenshots/replay-scoreboard.png) | ![Stats](docs/screenshots/stats.png) |

## Getting started

1. Download `Finals Replay_<version>_x64-setup.exe` from
   [Releases](../../releases) and run it. It installs for your user only (no
   admin prompt) and adds Finals Replay to the Start menu.
2. The first launch shows a short setup: your in-game name, recording quality,
   which games to record, the storage limit and whether to start with Windows.
   Every choice has a sensible default, so it can be skipped. Your name is how
   the app tells your elims and deaths apart from everyone else's; it can also
   be set later in **Settings**.
3. Play. The app waits in the tray, and reports show up under **Games** when
   each game ends.

With **Start with Windows** on (the default), the app launches hidden in the
tray at sign-in, so nothing needs opening before a game. It can be turned off in
Settings, or in Windows' Startup apps. Uninstall from Settings → Apps.

New versions show as an **Update** button in the top bar. One click downloads
the signed installer, closes the app cleanly and starts the new version. It
waits while a game is being recorded, and checking can be turned off in Settings.

Requires Windows 11 (Windows 10 is untested) with the English language pack (for Windows' built-in
text recognition) and WebView2 (included with Windows 11).

## Settings

| Setting | Default | |
|---|---|---|
| Recording quality | Low | Low 720p30 (~1.2 GB/h), Medium 900p30 (~2.3 GB/h), High 1080p60 (~4.5 GB/h), Max up to 1440p120 (~18 GB/h; not recommended) |
| Games to record | All | All, ranked only, or a custom set of modes |
| Storage limit | 40 GB | |
| Recordings folder | `%USERPROFILE%\Videos\Finals Replay` | |
| Game audio | On | System audio (no microphone) |
| Check for new versions | On | Asks GitHub for the latest release at launch and every 6 hours |
| Capture engine | Hardware | Standard is the fallback, and is used automatically if Hardware fails or its footage doesn't play back on your graphics card |

## How it works

```
 game window ──► capture (WGC) ──► GPU ──► H.264 encoder ──► 2-minute MP4 chunks
                     │
                     └─► ~3 fps frames ──► text recognition (HUD regions) ──► detector ──► game state ──► report
 WASAPI loopback ───────────────────────────────────────► encoder (audio)
```

| Piece | How |
|---|---|
| Game detection | Watches for `Discovery*.exe` and its window. Read-only: nothing touches the game process |
| Capture | Windows Graphics Capture of the game window (no yellow border, no cursor) |
| Encoding | Media Foundation hardware H.264 (your GPU's encoder) and AAC, in MP4 chunks |
| Audio | WASAPI loopback of the default output device, gap-filled to stay in sync |
| Screen reading | Windows' built-in OCR (`Windows.Media.Ocr`) on HUD and menu regions |
| Layout | Reads UI aspect ratio, HUD aspect ratio and HUD scale from the game's saved options and maps every frame onto a 1920×1080 reference |
| UI | Tauri 2 (WebView2) with a plain HTML/JS front end |

Detection is built in layers, with text recognition as raw input only: where text
can appear, repeated reads, game state (including the match clock), cross-checks
between sources, and healing from later evidence. The layers are described at the
top of [`app/src/lib.rs`](app/src/lib.rs).

- **A crash loses at most one chunk.** Unfinished games are autosaved every 20
  seconds and recovered on the next launch.
- **Footage outside games** is kept for 4 minutes as a pre-roll buffer, then deleted.
- **Ranked RS** is reconciled from every reading available: the pre-game screen,
  the in-match scoreboard, the results screen, and the next game's starting RS.

## Building from source

```powershell
cd app
cargo build --release
```

This produces `app\target\release\finals-replay.exe` (runs portable) and the
`hud-replay` developer tool. `app\ship.ps1 -Notes "..."` builds and drops a
side-by-side build in `dist\builds\<time>\`; add `-Installer` to build the
installer too (needs the Tauri CLI: `cargo install tauri-cli --version "^2"`).

Releases: bump the version in `app/Cargo.toml` and `app/tauri.conf.json`, then
push a matching tag (`git tag v0.3.0`, then `git push origin v0.3.0`). GitHub
Actions builds the installer, signs it for the updater and attaches it with
`latest.json` to a draft release. Installed apps are offered the update once the
release is published. Signing needs the private key: locally at
`%USERPROFILE%\.tauri\finals-replay.key`, and on GitHub as the
`TAURI_SIGNING_PRIVATE_KEY` repository secret.

Tests: `cargo test --lib` in `app`.

## Developer tools

All HUD regions and text patterns live in [`app/assets/hud_profile.json`](app/assets/hud_profile.json).
A copy at `%APPDATA%\FinalsReplay\hud_profile.json` overrides it without rebuilding.

With **Diagnostics captures** on, each game saves frames, every text-recognition
result and the game's layout to `<recordings>\diagnostics\<date>\`. `hud-replay`
re-runs detection over them offline:

```
hud-replay replay <diagnostics folder> --player NAME [--reocr]   re-run detection (optionally re-read saved frames)
hud-replay ocr <screenshot> --player NAME                         dump every region's text and signals
hud-replay rebuild <session.json> [out.json]                      re-process a saved report
hud-replay layouts <frame folders> [--hud-sized]                  check reading at other resolutions and aspect ratios
hud-replay capture-test <process.exe> <secs> <out dir>            exercise capture, encoding and audio on any window
```

`app/tools/score_reports.py` scores saved reports against the scoreboards they
read, and `app/tools/diff_reports.py` compares two sets of reports.

The UI can be developed in a browser with a mock backend: serve the repository
root (`python devtest/range_server.py 8765 .`) and open `http://localhost:8765/ui/index.html`.

## Files

- Settings and logs: `%APPDATA%\FinalsReplay\` (`settings.json`, `logs\app.log`)
- Recordings: `%USERPROFILE%\Videos\Finals Replay\` (`chunks\`, `sessions\`,
  `diagnostics\`, `ranked_history.json`)

## Support

If Finals Replay is useful to you, you can [support me on Ko-fi](https://ko-fi.com/quentinsoftpaw).

## License

Copyright (C) 2026 QuentinSoftpaw

Finals Replay is free software: you can redistribute it and/or modify it under
the terms of the GNU General Public License as published by the Free Software
Foundation, either version 3 of the License, or (at your option) any later
version. It is distributed in the hope that it will be useful, but WITHOUT ANY
WARRANTY; see [LICENSE](LICENSE) for the full terms.

Not covered by that license:

- The Saira fonts in `ui/fonts` are under the SIL Open Font License (see
  `ui/fonts/OFL.txt`).
- The rank icons in `ui/img/ranks` and other THE FINALS artwork belong to Embark
  Studios and are included only to match the game's look.

---

Finals Replay is a fan project and isn't affiliated with or endorsed by Embark Studios.
THE FINALS is a trademark of Embark Studios AB.
