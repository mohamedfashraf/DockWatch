# DockWatch: guide for Claude Code

DockWatch is a free, lightweight Windows desktop app that monitors and manages the drives in the owner's
**SSK dual-bay USB HDD dock** (JMicron JMS561-type bridge). It reads SMART data with `smartctl`
(smartmontools), shows health, temperature and usage, runs self-tests, spins drives down, ejects them, and alerts.

Owner: Mohamed (AI full-stack engineer). Wants direct, concise answers. Laptop: 14", Windows 11 x64.

## Architecture
A plain HTML/CSS/JS UI (`renderer/`, no build step) on a Tauri v2 / Rust backend (`src-tauri/`).
The UI talks to the backend only through `window.api`, defined in `renderer/tauri-api.js`.
(An Electron backend existed until 1.1.0 and was removed; it's in git history if ever needed.)

- `src-tauri/src/smart.rs`: smartctl discovery, parsing, health score, actions, speed test, demo data.
- `src-tauri/src/main.rs`: state, scheduler (8 s hot-plug check plus N-min SMART poll), tray, notifications, commands.
- `src-tauri/demo.json`: sample drives (edit it directly), so the UI runs with no hardware via `--demo`.
- The window is **destroyed** when it closes to the tray and re-created on open (`create_window`), so the tray costs ~5 MB.
  Keep that. Never hide the window instead of closing it.
- WebView2 runs with `--disable-gpu` (`additionalBrowserArgs` in `tauri.conf.json`): about half the RAM. Don't add effects that need a GPU (blur, `backdrop-filter`, big animations).
- Single instance: `tauri-plugin-single-instance`. A second launch focuses or re-creates the window.
- Measured footprint and method: `PERFORMANCE.md`. Re-measure after changes that could affect it.

## Commands
```powershell
npm install
npm run tauri:demo    # Tauri with sample drives
npm run tauri:dev     # Tauri, real drives (run VS Code as admin)
npm run tauri:build   # release installer (manifest = requireAdministrator)
cd src-tauri; cargo check; cargo clippy -- -D warnings
npm run icons         # rebuild renderer/icons.js after changing scripts/build-icons.js
```
Put Cargo output outside OneDrive (`CARGO_TARGET_DIR`), or builds are very slow.

## Your task list (in order)
Done: 0, 1, 2, 4 (installer 1.35 MB, 1.65 MB with the updater; tray 5.6 MB private), 5 (v1.1.0), plus compact mode, Lucide icons, the new app icon, and GitHub releases.
Task 3, verified on the owner's dock (2026-12-09, smartmontools 7.5): both bays found with plain `-d sat` (no usbjmicron fallback needed),
models, temps, volumes (D:, M:) and bars correct, speed test ~86–106 MB/s read / 55 MB/s write per bay.
Still to check by hand (admin window, clicks): a self-test run, spin down and sleep detection, history building up.
Task 6 done after 1.1.0: Electron backend removed (with Mohamed's OK). Next: those checks.

0. **Create the VS Code setup** (it couldn't be written remotely): `.vscode/extensions.json` recommending
   rust-analyzer, tauri-apps.tauri-vscode, even-better-toml and anthropic.claude-code; `.vscode/settings.json` with
   `rust-analyzer.linkedProjects: ["src-tauri/Cargo.toml"]`, clippy as the check command, and target/gen excluded;
   `.vscode/tasks.json` with npm tasks for tauri:demo, tauri:dev (default build task), tauri:build and `cargo check`.
1. **Make the Rust backend compile**: `cd src-tauri && cargo check`, fix errors and clippy warnings. Check Tauri v2 API names (tray builder, `show_menu_on_left_click`, notification plugin) against the installed versions.
2. Run `npm run tauri:demo`: check every screen (cards, drawer tabs, self-test progress, settings, theme switch, custom title bar buttons, dragging).
3. Run with real drives (admin). Verify detection of both dock bays (`sat`, then `usbjmicron,0/1` fallback), drive letters and volume bars, temperature history, sleep detection (`-n standby`), and the self-test flow.
4. Make the release build: `npm run tauri:build`. Target installer is under 10 MB and idle RAM in the tray is about 40 MB. Optionally bundle `smartctl.exe` in `vendor/smartctl/`.
5. Done in 1.1.0: per-bay **speed test** (unbuffered, write-through I/O on a 512 MB temp file), CSV export to Downloads (`app_save_file`, .csv only), per-drive mute
   (`settings.muted`, serials), and a 24 h / 7 d / 30 d chart range (`settings.historyDays`; history keeps 30 days).
   `cargo test --release -- --ignored` runs the real benchmark on a temp file.
6. Done: Electron backend removed.

## Design rules (strict)
- **Minimal monochrome**: soft graphite grey (dark theme, owner found pure black too harsh) or white (light theme), with greys for hierarchy. No gradients, glows or brand colours.
- **Red (`--danger`) only for real danger**: at-risk drive, failing attribute, bad sectors, hot (≥55 °C), full volume, abort. The one exception (owner's request): the live "Monitoring" pill dot is green (`--ok`). Nothing else gets colour.
- Theme: Auto (follows Windows) / Dark (graphite) / Black (pure black, `:root.black`) / Light. All colours come from CSS variables in `renderer/styles.css`.
- Window opens at ~80% of the screen, capped at 1240×800 and centred, because the owner's laptop is 14". Layout must work down to 820×540.
- Fonts: Inter, then Segoe UI Variable. Tabular numbers for figures. Lines are 1px `--line`, radius 14px.
- Keep the UI framework-free and accessible (focus rings, `prefers-reduced-motion`).
- **Icons: Lucide only, never hand-drawn.** Add an icon to the map in `scripts/build-icons.js`, run `npm run icons`, use `ICONS.<key>`
  (or `<i data-i="key"></i>` in HTML). The app icon is `src-tauri/icons/app-icon.svg` (Lucide hard-drive); regenerate it with `npx tauri icon`.
- Dock only: the app lists, counts and alerts on USB (dock) drives, never the laptop's own disks. Each dock drive has `bay`
  (from the LUN at the end of the Get-Disk path) and `dock` ("SSK"); the grid has one slot per bay and shows an empty bay.
- Two layouts: Cards and **Compact** (`settings.density`, Ctrl+L). New drive info must appear in both views.
- Settings is a full page (`#settingsPage`, Ctrl+,): a sidebar (General, Alerts, Appearance, Updates, About) and one panel at a time of `.set-card` rows.
- Drive drawer: header, a 4-stat strip, one toolbar row (rarer actions in the ⋯ menu), tabs; every tab uses `sec()` sections (heading + bordered card), the same look as Settings.

## Git and releases
- Public repo: github.com/mohamedfashraf/DockWatch. Commit as the owner's git identity. **No Claude co-author trailers.**
- Release: add an entry to `renderer/changelog.js` (the app shows it in Settings > Updates; the workflow copies it into latest.json
  and the release notes, and fails without it), bump the version in package.json, tauri.conf.json and Cargo.toml, commit "Release x.y.z", push a tag `vx.y.z`.
  `.github/workflows/release.yml` builds and publishes the setup and portable exe. `check.yml` runs on main.
- **In-app updates** (since 1.2.0): `tauri-plugin-updater` (native-tls, to stay small) reads
  `releases/latest/download/latest.json`, which the release workflow writes. The installer is signed with the repo
  secret `TAURI_SIGNING_PRIVATE_KEY`; the owner's copy is `%USERPROFILE%.tauridockwatch-updater.key`. **Losing that key
  means installed apps can never update again**, and changing the pubkey in tauri.conf.json strands older versions.
  Local `npm run tauri:build` doesn't sign; `src-tauri/tauri.release.conf.json` turns signing on in CI.
  The portable exe can't update in place (no uninstall.exe beside it), so it opens the release page instead.

## Domain notes
- SMART access on Windows needs **admin**. The UI shows a "Restart as administrator" banner when not elevated.
- smartctl exit codes are bitmasks: parse the JSON anyway; only bits 0–1 mean the command failed.
- `/dev/sdX` on Windows maps to `\\.\PhysicalDriveN` (a=0). Match volumes by disk number, then by serial.
- The SSK dock reports **the same USB serial for both bays** (`Get-Disk`), so volume matching must use the disk number.
- `smartctl --version` acts immediately: pass `-j` **before** it, or the output is plain text.
- Attribute 199 (CRC) almost always means cable or dock, not the disk. Say so in the UI.
- Offline clone is a hardware feature of the dock; software can't control it.
- Elevated apps can't autostart via the Run key, so use a Task Scheduler logon task with `/RL HIGHEST`.
- Never run destructive disk commands (format, wipe, write tests on raw devices). Benchmarks must use a temp file on a mounted volume.
