# How light is DockWatch?

DockWatch runs all day in the tray, so it has to cost almost nothing. This page has the measured numbers for the
Tauri (Rust) build that ships in Releases, next to the Electron build it replaced (removed from the repo after 1.1.0).

**Summary:** the installer is **1.65 MB** (1.35 MB before the in-app updater was added in 1.2.0). In the tray DockWatch is **one process using 5.6 MB** of private memory,
with no measurable CPU. With the window open it uses about 120 MB, all of that in WebView2, the browser engine
built into Windows that draws the window.

## Results

| | **DockWatch (Tauri)** | Same app on Electron | Difference |
|---|---:|---:|---:|
| Installer | **1.65 MB** | not built (Electron runtime alone is 358 MB unpacked) | |
| Program file | **3.8 MB** `dockwatch.exe` | 239 MB `electron.exe` + 119 MB runtime files | ~94× smaller |
| **In the tray: private memory** | **5.6 MB** | 203.5 MB | **36× less** |
| In the tray: working set | 32 MB | 365 MB | 11× less |
| In the tray: processes | **1** | 4 | |
| Window open: private memory | 119.6 MB | 205.2 MB | 42% less |
| Window open: working set | 358 MB | 365 MB | about the same |
| Window open: processes | 7 (1 app + 6 WebView2) | 4 | |
| Idle CPU, window open or in tray | < 0.01% | < 0.01% | |
| Time until the window appears | ~0.4 s | ~0.5 s | |

**Private memory** is the RAM a program actually takes for itself, and it's the best number for "how heavy is it".
**Working set** also counts shared system files that WebView2 or Chromium map into every process, so it adds the
same shared pages several times over. It looks bigger than the real cost.

## Why it is this light

1. **Rust backend, no bundled browser.** Electron ships a whole Chromium and Node.js inside every app. Tauri uses
   WebView2, which is already part of Windows 11, so the app is one 3.8 MB file. The Rust process doing all the
   work (SMART polling, hot-plug checks, alerts, tray) uses **5.4 MB** of private memory.
2. **The window is closed for real when you close it.** Closing to the tray destroys the window and its six
   WebView2 processes; only the Rust process stays. All state (drives, history, running self-tests) lives in Rust,
   so reopening the window (under half a second) picks up exactly where it was. If DockWatch starts with Windows, the
   window isn't created until you open it.
3. **Software rendering.** The UI is flat, monochrome and mostly static, so WebView2 runs without a GPU process.
   That halves its private memory (257 MB → 120 MB with the window open) with no visible difference.
4. **No UI framework.** The interface is plain HTML, CSS and JavaScript: 68 KB in total, with no React and no
   bundler. The 24 Lucide icons used are pre-built into a single 5.6 KB file (`renderer/icons.js`) rather than
   loading an icon library.
5. **Cheap background work.** The hot-plug check every 8 s is one `smartctl --scan` call. A full SMART read only
   happens every N minutes (5 by default) or when a drive is plugged in or removed. With "Don't wake sleeping
   drives" on, background checks use `-n standby` and never spin up a sleeping disk.
6. **Small release build.** Optimised for size (`opt-level = "s"`), link-time optimisation, debug symbols removed,
   `panic = "abort"`.

## Private memory as each improvement was added

| Step | Window open | In the tray |
|---|---:|---:|
| Electron build | 205.2 MB | 203.5 MB |
| First Tauri build | 256.7 MB | (not measured) |
| + software rendering | 119.6 MB | (not measured) |
| + window destroyed on close (current) | 119.6 MB | **5.6 MB** |

Switching to Tauri alone did not make the app lighter. With the window open, the first Tauri build used more
memory than Electron. The savings came from software rendering and from not keeping a browser alive in the
background.

## How this was measured

- Machine: Windows 11 Home, AMD Ryzen 7 5800HS (16 threads), 16 GB RAM, 125% display scaling.
- Build: `npm run tauri:build` (release), both apps run in demo mode (`--demo`) with the same three sample drives,
  window 1216×697.
- Each run: start the app and wait 15 s; sum memory across the app's whole process tree (the app plus every
  WebView2 or Chromium child process); measure CPU over 30 s; send the window a close message (closes to the tray);
  wait 30 s; measure again.
- Memory is the sum of `PrivateMemorySize64` and `WorkingSet64` (Windows `Get-Process`) over all processes in the
  tree. Startup time is from process start until the window exists.
- With real drives, background SMART reads add short bursts of `smartctl.exe` (a separate, short-lived process)
  every few minutes. They aren't counted above, and they don't change the idle numbers.
