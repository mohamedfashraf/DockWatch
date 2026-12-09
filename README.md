# DockWatch

A free, minimal drive-health monitor for Windows, made for USB docks such as the **SSK dual-bay dock**.
It shows a health score, temperatures and their history, SMART attributes, and self-tests, and it can spin drives
down, eject them safely, and send tray alerts.

**Super light:** 1.65 MB installer, and **5.6 MB of RAM** while it watches your drives from the tray.
See [PERFORMANCE.md](PERFORMANCE.md) for the measurements.

## Download

Get the latest `DockWatch_x.y.z_x64-setup.exe` from [Releases](../../releases/latest).
There's also a portable `.exe` that runs without installing.
The installed app updates itself: when a new version is out, a banner offers **Install and restart**.

DockWatch reads SMART data through [smartmontools](https://www.smartmontools.org) (free, GPL). If it isn't
installed, the app offers a one-click `winget` install. SMART access on Windows needs administrator rights, so
the app asks for them when it starts.

## Features

- Health score (0 to 100) per drive, from reallocated, pending and uncorrectable sectors, SSD and NVMe wear,
  temperature, and self-test results
- Finds both bays of JMicron/ASMedia dual-bay docks (`sat`, then `usbjmicron,0/1` fallbacks)
- Temperature history chart (24 h, 7 days or 30 days), plus alerts for high temperature, new bad sectors, and
  drives connected or removed. Alerts can be muted per drive.
- Sequential read/write **speed test** per bay, through a 512 MB temp file with Windows caching off (it never
  writes to the raw disk, and deletes the file afterwards)
- **CSV export** of a drive's info, SMART attributes, self-test log and history to your Downloads folder
- Quick and extended self-tests with live progress, spin down and wake (with live progress on the card), and safe eject
- Doesn't wake sleeping drives during background checks
- Cards or **compact** layout (Ctrl+L), Black, White, or follow Windows
- Updates itself from GitHub Releases (signed; checked every few hours, you choose when to install)
- Starts with Windows, hidden in the tray (Task Scheduler logon task, because the app runs elevated)

## Develop

```powershell
winget install -e --id OpenJS.NodeJS.LTS
winget install -e --id Rustlang.Rustup          # accept the C++ Build Tools prompt
winget install -e --id smartmontools.smartmontools
npm install
```

| Command | What it does |
|---|---|
| `npm run tauri:demo` | UI with sample drives, no hardware or admin needed |
| `npm run tauri:dev` | Real drives (run VS Code as administrator) |
| `npm run tauri:build` | Installer in `src-tauri/target/release/bundle/nsis` |
| `npm run icons` | Rebuild `renderer/icons.js` from Lucide |

Tip: keep the Rust build output outside OneDrive, or the first build crawls:
`setx CARGO_TARGET_DIR "%USERPROFILE%\dockwatch-target"`.

## Releasing

Bump the version in `package.json`, `src-tauri/tauri.conf.json` and `src-tauri/Cargo.toml`, wait for the
**Check** workflow on `main` to turn green, then push a tag:

```powershell
git tag v1.0.1; git push origin v1.0.1
```

The **Build & Release** workflow builds the installer and the portable exe on GitHub, signs the installer for
the in-app updater, and publishes the release with `latest.json`. Signing needs the repo secret
`TAURI_SIGNING_PRIVATE_KEY` (the private key from `npx tauri signer generate`; its public key is in `tauri.conf.json`).

## Licence

MIT. Icons are from [Lucide](https://lucide.dev) (ISC).
