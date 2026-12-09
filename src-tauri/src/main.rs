// DockWatch — Tauri (Rust) backend. The UI talks to it through renderer/tauri-api.js.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod smart;

use serde_json::{json, Value};
use smart::Env;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, State, WebviewWindow, WindowEvent};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_updater::UpdaterExt;

const RELEASES: &str = "https://github.com/mohamedfashraf/DockWatch/releases";

#[derive(Default)]
struct Memo {
    first: bool,
    level: String,
    realloc: f64,
    pending: f64,
    crc: f64,
    temp_at: u64,
    model: String,
}

struct Core {
    demo: bool,
    dir: PathBuf,
    history_file: PathBuf,
    resource_dir: Option<PathBuf>,
    env: Mutex<Option<Env>>,
    state: Mutex<Value>,
    settings: Mutex<Value>,
    history: Mutex<Value>,
    bench_file: PathBuf,
    benching: AtomicBool,
    memo: Mutex<HashMap<String, Memo>>,
    prev_serials: Mutex<Option<HashSet<String>>>,
    scanning: AtomicBool,
    tray_hint: AtomicBool,
    update_seen: Mutex<String>,
    /// Self-tests being watched: id -> (model, "short" | "long" | ""). Lives here so it survives the window closing.
    watch_tests: Mutex<HashMap<String, (String, String)>>,
}

type CoreState<'a> = State<'a, Arc<Core>>;

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn defaults() -> Value {
    json!({ "pollMinutes": 5, "tempWarn": 50, "notify": true, "noWake": true, "minimizeToTray": true,
            "launchAtLogin": false, "unit": "C", "view": "auto", "theme": "system", "density": "comfortable",
            "muted": [], "names": {}, "historyDays": 1, "autoUpdate": true })
}

fn load_json(path: &PathBuf, def: Value) -> Value {
    let saved: Value = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let mut out = def;
    if let (Some(o), Some(s)) = (out.as_object_mut(), saved.as_object()) {
        for (k, v) in s {
            o.insert(k.clone(), v.clone());
        }
    }
    out
}

fn save_json(path: PathBuf, v: &Value) {
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let _ = std::fs::write(path, v.to_string());
}

impl Core {
    fn env(&self, force: bool) -> Env {
        let mut e = self.env.lock().unwrap();
        if force || e.is_none() {
            *e = Some(smart::detect_env(self.demo, self.resource_dir.as_deref()));
        }
        e.clone().unwrap()
    }
    fn setting(&self, k: &str) -> Value {
        self.settings.lock().unwrap()[k].clone()
    }
    fn flag(&self, k: &str) -> bool {
        self.setting(k).as_bool().unwrap_or(false)
    }
}

fn core(app: &AppHandle) -> Arc<Core> {
    app.state::<Arc<Core>>().inner().clone()
}

fn push(app: &AppHandle) {
    let st = core(app).state.lock().unwrap().clone();
    let _ = app.emit("state", st);
}

fn notify(app: &AppHandle, title: &str, body: &str) {
    if !core(app).flag("notify") {
        return;
    }
    let _ = app.notification().builder().title(title).body(body).show();
}

fn main_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("main")
}

/// The window, and with it every WebView2 process, exists only while it is open. Closing to the tray
/// destroys it, so the tray costs just this Rust process (~5 MB private) instead of ~250 MB of WebView2.
/// State lives here in Rust, so a re-created window picks up exactly where it was.
fn create_window(app: &AppHandle) -> Option<WebviewWindow> {
    let cfg = app.config().app.windows.iter().find(|w| w.label == "main")?.clone();
    let w = tauri::WebviewWindowBuilder::from_config(app, &cfg).ok()?.build().ok()?;
    size_window(&w);
    apply_theme(app);
    Some(w)
}

fn show_window(app: &AppHandle) {
    let reveal = |w: WebviewWindow| {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    };
    match main_window(app) {
        Some(w) => reveal(w),
        // Building a window inside an event handler can deadlock on Windows (wry#583): do it off-thread.
        None => {
            let app = app.clone();
            std::thread::spawn(move || {
                if let Some(w) = create_window(&app) {
                    reveal(w);
                }
            });
        }
    }
}

/// First close-to-tray only: tell the user DockWatch is still running.
fn tray_hint(app: &AppHandle) {
    let c = core(app);
    if c.tray_hint.swap(true, Ordering::SeqCst) || c.flag("trayHintShown") {
        return;
    }
    notify(app, "DockWatch is still running", "Monitoring continues in the system tray. Right-click the tray icon to quit.");
    let mut s = c.settings.lock().unwrap();
    s["trayHintShown"] = json!(true);
    save_json(c.dir.join("settings.json"), &s);
}

// ---------------- scanning ----------------

fn refresh(app: &AppHandle, manual: bool) -> Value {
    let c = core(app);
    if c.scanning.swap(true, Ordering::SeqCst) {
        return c.state.lock().unwrap().clone();
    }
    c.state.lock().unwrap()["scanning"] = json!(true);
    push(app);

    let env = c.env(false);
    let mut error = Value::Null;
    if env.smartctl.is_none() {
        c.state.lock().unwrap()["drives"] = json!([]);
        error = json!("smartctl-missing");
    } else {
        let no_wake = c.flag("noWake") && !manual;
        let fresh = smart::collect(&env, no_wake);
        let prev: Vec<Value> = c.state.lock().unwrap()["drives"].as_array().cloned().unwrap_or_default();
        let mut drives: Vec<Value> = fresh
            .into_iter()
            .map(|d| {
                if d["asleep"] != json!(true) {
                    return d;
                }
                match prev.iter().find(|p| p["id"] == d["id"] && p["model"].is_string()) {
                    Some(p) => {
                        let mut p = p.clone();
                        p["asleep"] = json!(true);
                        p
                    }
                    None => {
                        let mut d = d;
                        d["model"] = json!("Sleeping drive");
                        d["health"] = json!({ "score": null, "level": "unknown", "issues": [], "label": "Asleep" });
                        d["attrs"] = json!([]);
                        d["volumes"] = json!([]);
                        d["selfTest"] = json!({ "log": [] });
                        d
                    }
                }
            })
            .collect();
        let lasts = annotate_trends(&c, &mut drives);
        record_history(&c, &drives);
        check_alerts(app, &c, &drives, &lasts);
        c.state.lock().unwrap()["drives"] = json!(drives);
    }
    {
        let mut st = c.state.lock().unwrap();
        st["error"] = error;
        st["env"] = env.to_json();
        st["lastScan"] = json!(now_ms());
        st["scanning"] = json!(false);
    }
    c.scanning.store(false, Ordering::SeqCst);
    push(app);
    update_tray(app);
    let st = c.state.lock().unwrap().clone();
    st
}

/// The name the owner gave a drive (Settings "names", by serial), else its model.
fn display_name(c: &Core, d: &Value) -> String {
    let serial = s(&d["serial"]);
    match c.setting("names")[&serial].as_str().map(str::trim) {
        Some(n) if !n.is_empty() && !serial.is_empty() => n.to_string(),
        _ => d["model"].as_str().unwrap_or("Drive").to_string(),
    }
}

/// Adds `trend` (what got worse over the last 7 days) to each dock drive and returns each drive's previous
/// history sample, so alerts also catch changes that happened while DockWatch was closed or the drive was out.
fn annotate_trends(c: &Core, drives: &mut [Value]) -> HashMap<String, Value> {
    let h = c.history.lock().unwrap();
    let week = now_ms().saturating_sub(7 * 86_400_000);
    let mut lasts = HashMap::new();
    for d in drives.iter_mut() {
        let serial = s(&d["serial"]);
        if serial.is_empty() || d["isUsb"] != json!(true) || d["asleep"] == json!(true) {
            continue;
        }
        let Some(arr) = h[&serial].as_array() else { continue };
        if let Some(last) = arr.last() {
            lasts.insert(serial.clone(), last.clone());
        }
        let Some(base) = arr.iter().find(|p| p["t"].as_u64().is_some_and(|t| t >= week)) else { continue };
        let mut t = json!({ "since": base["t"] });
        let mut worse = vec![];
        for (k, label) in [("realloc", "Reallocated sectors"), ("pending", "Pending sectors"), ("crc", "CRC errors")] {
            if let (Some(a), Some(b)) = (base[k].as_f64(), d[k].as_f64()) {
                if b > a {
                    t[k] = json!([a, b]);
                    if k != "crc" {
                        worse.push(format!("{label} rose from {a} to {b} this week"));
                    }
                }
            }
        }
        if let (Some(a), Some(b)) = (base["score"].as_f64(), d["health"]["score"].as_f64()) {
            if b <= a - 3.0 {
                t["score"] = json!([a, b]);
            }
        }
        // A count that keeps growing matters more than a stable one: never call such a drive healthy.
        if !worse.is_empty() {
            if let Some(issues) = d["health"]["issues"].as_array_mut() {
                for w in worse.iter().rev() {
                    issues.insert(0, json!(w));
                }
            }
            if d["health"]["level"] == "good" {
                d["health"]["level"] = json!("warn");
                d["health"]["label"] = json!("Needs attention");
            }
        }
        d["trend"] = t;
    }
    lasts
}

fn record_history(c: &Core, drives: &[Value]) {
    let now = now_ms();
    let mut h = c.history.lock().unwrap();
    for d in drives {
        let serial = d["serial"].as_str().unwrap_or("");
        if d["asleep"] == json!(true) || serial.is_empty() {
            continue;
        }
        if !h[serial].is_array() {
            h[serial] = json!([]);
        }
        let arr = h[serial].as_array_mut().unwrap();
        if arr.last().and_then(|l| l["t"].as_u64()).is_some_and(|t| now - t < 60_000) {
            continue;
        }
        arr.push(json!({ "t": now, "temp": d["temp"], "score": d["health"]["score"], "realloc": d["realloc"], "pending": d["pending"], "crc": d["crc"] }));
        // Keep 30 days (the longest chart range), capped so the file stays small.
        let keep_from = now.saturating_sub(30 * 86_400_000);
        arr.retain(|p| p["t"].as_u64().is_some_and(|t| t >= keep_from));
        if arr.len() > 10_000 {
            let cut = arr.len() - 10_000;
            arr.drain(0..cut);
        }
    }
    save_json(c.history_file.clone(), &h);
}

fn check_alerts(app: &AppHandle, c: &Core, drives: &[Value], lasts: &HashMap<String, Value>) {
    // Only the dock's drives: the laptop's own disks are not what DockWatch watches.
    let live: Vec<&Value> = drives.iter().filter(|d| d["isUsb"] == json!(true) && d["serial"].as_str().is_some_and(|s| !s.is_empty())).collect();
    let serials: HashSet<String> = live.iter().map(|d| d["serial"].as_str().unwrap().to_string()).collect();
    let muted: HashSet<String> = c.setting("muted").as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default();
    let say = |serial: &str, title: &str, body: &str| {
        if !muted.contains(serial) {
            notify(app, title, body);
        }
    };
    let mut memo = c.memo.lock().unwrap();
    {
        let mut prev = c.prev_serials.lock().unwrap();
        if let Some(p) = prev.as_ref() {
            for d in &live {
                let s = d["serial"].as_str().unwrap();
                if !p.contains(s) {
                    let cap = d["capacity"].as_f64().unwrap_or(0.0);
                    let cap = if cap >= 1e12 { format!("{:.1} TB", cap / 1e12) } else { format!("{} GB", (cap / 1e9).round()) };
                    let bay = d["bay"].as_i64().map(|b| format!(" in bay {b}")).unwrap_or_default();
                    say(s, "Drive connected", &format!("{}{bay} ({cap}) · health {}%", display_name(c, d), d["health"]["score"]));
                }
            }
            for s in p.difference(&serials) {
                let name = memo.get(s).map(|m| m.model.clone()).unwrap_or_else(|| "A drive".into());
                say(s, "Drive removed", &format!("{name} was disconnected"));
            }
        }
        *prev = Some(serials);
    }
    let warn = c.setting("tempWarn").as_f64().unwrap_or(50.0);
    let now = now_ms();
    for d in live {
        if d["asleep"] == json!(true) {
            continue;
        }
        let model = display_name(c, d);
        let serial = d["serial"].as_str().unwrap();
        let m = memo.entry(serial.to_string()).or_insert_with(|| Memo { first: true, ..Default::default() });
        let level = d["health"]["level"].as_str().unwrap_or("").to_string();
        let realloc = d["realloc"].as_f64().unwrap_or(0.0);
        let pending = d["pending"].as_f64().unwrap_or(0.0);
        let crc = d["crc"].as_f64().unwrap_or(0.0);
        // First reading since launch (or since the drive came back): compare with the last stored sample.
        if m.first {
            if let Some(last) = lasts.get(serial) {
                m.first = false;
                m.level.clone_from(&level);
                m.realloc = last["realloc"].as_f64().unwrap_or(realloc);
                m.pending = last["pending"].as_f64().unwrap_or(pending);
                m.crc = last["crc"].as_f64().unwrap_or(crc);
            }
        }
        if !m.first {
            if level == "bad" && m.level != "bad" {
                let why = d["health"]["issues"][0].as_str().unwrap_or("health dropped");
                say(serial, "Drive at risk", &format!("{model}: {why}. Back up your data."));
            }
            if realloc > m.realloc {
                say(serial, "Reallocated sectors increased", &format!("{model}: {} → {}", m.realloc, realloc));
            }
            if pending > m.pending {
                say(serial, "Pending sectors detected", &format!("{model}: {pending} unstable sectors"));
            }
            if crc > m.crc {
                say(serial, "Connection errors", &format!("{model}: CRC errors rose from {} to {crc}. Usually the USB cable or the dock, not the disk: reseat the drive or try another cable.", m.crc));
            }
        }
        if let Some(t) = d["temp"].as_f64() {
            if t >= warn && now - m.temp_at > 30 * 60_000 {
                m.temp_at = now;
                say(serial, "Drive temperature high", &format!("{model} is at {t}°C (limit {warn}°C). Improve airflow around the dock."));
            }
        }
        m.first = false;
        m.level = level;
        m.realloc = realloc;
        m.pending = pending;
        m.crc = crc;
        m.model = model;
    }
}

fn find_drive(c: &Core, id: &str) -> Option<Value> {
    c.state.lock().unwrap()["drives"].as_array()?.iter().find(|d| d["id"] == id).cloned()
}

// ---------------- tray ----------------

/// "D: Media HDD" from the first volume, else a short model name ("ST1000LM024", "WD10SPZX-60Z10T0").
fn tray_name(d: &Value, names: &Value) -> String {
    let nick = names[s(&d["serial"])].as_str().map(str::trim).filter(|n| !n.is_empty());
    let model = d["model"].as_str().unwrap_or("Drive");
    let model = model.strip_prefix("WDC ").unwrap_or(model);
    let short = match model.split(' ').next() {
        Some(w) if w.chars().any(|c| c.is_ascii_digit()) => w.to_string(),
        _ => model.split(' ').take(3).collect::<Vec<_>>().join(" "),
    };
    match d["volumes"].as_array().and_then(|v| v.first()) {
        Some(v) => {
            let letter = v["letter"].as_str().unwrap_or("?");
            let label = nick.or(v["label"].as_str().filter(|l| !l.trim().is_empty())).unwrap_or(&short);
            format!("{letter}: {label}")
        }
        None => nick.map(String::from).unwrap_or(short),
    }
}

/// Tray tooltip: one status line, then one short line per dock drive. Windows cuts tooltips at 127 chars.
fn update_tray(app: &AppHandle) {
    let Some(tray) = app.tray_by_id("main") else { return };
    let c = core(app);
    let names = c.setting("names");
    let st = c.state.lock().unwrap();
    let all: Vec<&Value> = st["drives"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    let usb: Vec<&Value> = all.iter().copied().filter(|d| d["isUsb"] == json!(true)).collect();
    let drives = if usb.is_empty() { all } else { usb };
    let awake: Vec<&&Value> = drives.iter().filter(|d| d["asleep"] != json!(true)).collect();
    let count = |lvl: &str| awake.iter().filter(|d| d["health"]["level"] == lvl).count();
    let (bad, warn) = (count("bad"), count("warn"));
    let plural = |n: usize| if n == 1 { "drive" } else { "drives" };
    let status = if drives.is_empty() {
        if st["scanning"] == json!(true) { "Scanning…".to_string() } else { "No drives found".to_string() }
    } else if bad > 0 {
        format!("{bad} {} at risk", plural(bad))
    } else if warn > 0 {
        format!("{warn} {} need{} attention", plural(warn), if warn == 1 { "s" } else { "" })
    } else if awake.is_empty() {
        "All drives asleep".to_string()
    } else {
        "All drives healthy".to_string()
    };
    let mut tip = format!("DockWatch · {status}");
    for d in &drives {
        let detail = if d["asleep"] == json!(true) {
            "asleep".to_string()
        } else {
            d["temp"].as_i64().map(|t| format!("{t}°C")).unwrap_or_else(|| "no data".into())
        };
        let line = format!("\n{} · {detail}", tray_name(d, &names));
        if tip.chars().count() + line.chars().count() > 127 {
            break;
        }
        tip.push_str(&line);
    }
    let _ = tray.set_tooltip(Some(tip));
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let menu = Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, "open", "Open DockWatch", true, None::<&str>)?,
            &MenuItem::with_id(app, "scan", "Scan now", true, None::<&str>)?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?,
        ],
    )?;
    let mut b = TrayIconBuilder::with_id("main").tooltip("DockWatch").menu(&menu).show_menu_on_left_click(false);
    if let Some(icon) = app.default_window_icon() {
        b = b.icon(icon.clone());
    }
    b.on_menu_event(|app, ev| match ev.id.as_ref() {
        "open" => show_window(app),
        "scan" => {
            let a = app.clone();
            std::thread::spawn(move || refresh(&a, true));
        }
        "quit" => app.exit(0),
        _ => {}
    })
    .on_tray_icon_event(|tray, ev| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
            show_window(tray.app_handle());
        }
    })
    .build(app)?;
    Ok(())
}

// ---------------- window ----------------

/// ~80% of the screen, capped — comfortable on 13–14" laptops.
fn size_window(w: &WebviewWindow) {
    if let Ok(Some(m)) = w.current_monitor() {
        let scale = m.scale_factor();
        let lw = m.size().width as f64 / scale;
        let lh = m.size().height as f64 / scale - 48.0; // taskbar
        let width = (lw * 0.8).clamp(860.0, 1240.0);
        let height = (lh * 0.82).clamp(560.0, 800.0);
        let _ = w.set_size(LogicalSize::new(width, height));
        let _ = w.center();
    }
}

fn apply_theme(app: &AppHandle) {
    let theme = core(app).setting("theme");
    if let Some(w) = main_window(app) {
        let t = match theme.as_str() {
            Some("dark" | "black") => Some(tauri::Theme::Dark),
            Some("light") => Some(tauri::Theme::Light),
            _ => None,
        };
        let _ = w.set_theme(t);
    }
}

fn set_autostart(enable: bool) {
    if !cfg!(windows) {
        return;
    }
    // Elevated apps can't use the Run registry key, so use a logon task with highest privileges.
    if enable {
        if let Ok(exe) = std::env::current_exe() {
            let tr = format!("\"{}\" --hidden", exe.display());
            smart::run("schtasks", &["/Create", "/TN", "DockWatch", "/TR", &tr, "/SC", "ONLOGON", "/RL", "HIGHEST", "/F"], 20);
        }
    } else {
        smart::run("schtasks", &["/Delete", "/TN", "DockWatch", "/F"], 20);
    }
}

// ---------------- commands ----------------

#[tauri::command]
fn state_get(c: CoreState) -> Value {
    c.state.lock().unwrap().clone()
}

#[tauri::command]
async fn scan_now(app: AppHandle) -> Value {
    tauri::async_runtime::spawn_blocking(move || refresh(&app, true)).await.unwrap_or(Value::Null)
}

#[tauri::command]
async fn drive_selftest(app: AppHandle, id: String, kind: String) -> Value {
    let c = core(&app);
    let env = c.env(false);
    let (id2, kind2) = (id.clone(), kind.clone());
    let r = tauri::async_runtime::spawn_blocking(move || smart::start_self_test(&env, &id2, &kind2)).await.unwrap_or(Value::Null);
    if r["ok"] == json!(true) {
        let model = find_drive(&c, &id).and_then(|d| d["model"].as_str().map(String::from)).unwrap_or_default();
        c.watch_tests.lock().unwrap().insert(id.clone(), (model, kind.clone()));
        c.state.lock().unwrap()["tests"][&id] = json!({ "running": true, "remaining": 90, "text": "Starting…", "kind": kind });
        push(&app);
    }
    r
}

#[tauri::command]
async fn drive_teststatus(app: AppHandle, id: String) -> Value {
    let env = core(&app).env(false);
    tauri::async_runtime::spawn_blocking(move || smart::self_test_status(&env, &id)).await.unwrap_or(Value::Null)
}

#[tauri::command]
async fn drive_aborttest(app: AppHandle, id: String) -> Value {
    let c = core(&app);
    let env = c.env(false);
    let id2 = id.clone();
    let r = tauri::async_runtime::spawn_blocking(move || smart::abort_self_test(&env, &id2)).await.unwrap_or(Value::Null);
    c.watch_tests.lock().unwrap().remove(&id);
    if let Some(t) = c.state.lock().unwrap()["tests"].as_object_mut() {
        t.remove(&id);
    }
    push(&app);
    r
}

#[tauri::command]
async fn drive_standby(app: AppHandle, id: String) -> Value {
    let c = core(&app);
    let env = c.env(false);
    let id2 = id.clone();
    let r = tauri::async_runtime::spawn_blocking(move || smart::standby(&env, &id2)).await.unwrap_or(Value::Null);
    if r["ok"] == json!(true) {
        if let Some(arr) = c.state.lock().unwrap()["drives"].as_array_mut() {
            if let Some(d) = arr.iter_mut().find(|d| d["id"] == id.as_str()) {
                d["asleep"] = json!(true);
            }
        }
        push(&app);
    }
    r
}

#[tauri::command]
async fn drive_eject(app: AppHandle, id: String) -> Value {
    let c = core(&app);
    let env = c.env(false);
    let letters: Vec<String> = find_drive(&c, &id)
        .and_then(|d| d["volumes"].as_array().map(|v| v.iter().filter_map(|x| x["letter"].as_str().map(String::from)).collect()))
        .unwrap_or_default();
    let r = tauri::async_runtime::spawn_blocking(move || smart::eject(&env, &letters)).await.unwrap_or(Value::Null);
    let a = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(2500));
        refresh(&a, false);
    });
    r
}

/// "Safe to unplug": flush and eject every dock volume (Windows parks the heads), and spin down drives
/// that have no volume. Succeeds once no dock drive has a mounted volume any more.
#[tauri::command]
async fn dock_eject(app: AppHandle) -> Value {
    let c = core(&app);
    let dock: Vec<Value> = c.state.lock().unwrap()["drives"].as_array().map(|a| a.iter().filter(|d| d["isUsb"] == json!(true)).cloned().collect()).unwrap_or_default();
    if dock.is_empty() {
        return json!({ "ok": false, "message": "There are no drives in the dock" });
    }
    if c.demo {
        std::thread::sleep(Duration::from_millis(1200));
        if let Some(a) = c.state.lock().unwrap()["drives"].as_array_mut() {
            a.retain(|d| d["isUsb"] != json!(true));
        }
        push(&app);
        update_tray(&app);
        return json!({ "ok": true, "message": "Safe to unplug the dock (demo)" });
    }
    let env = c.env(false);
    let a = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let has_vol = |d: &Value| d["volumes"].as_array().is_some_and(|v| !v.is_empty());
        for d in dock.iter().filter(|d| !has_vol(d) && d["asleep"] != json!(true)) {
            smart::standby(&env, &s(&d["id"]));
        }
        let letters: Vec<String> = dock.iter().flat_map(|d| d["volumes"].as_array().cloned().unwrap_or_default()).filter_map(|v| v["letter"].as_str().map(String::from)).collect();
        if !letters.is_empty() {
            smart::eject(&env, &letters);
        }
        std::thread::sleep(Duration::from_millis(3000));
        // A scan already in progress would return old data: let it finish first.
        for _ in 0..60 {
            if !core(&a).scanning.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let st = refresh(&a, false);
        let busy: Vec<String> = st["drives"].as_array().map(|v| {
            v.iter().filter(|d| d["isUsb"] == json!(true) && has_vol(d)).map(|d| display_name(&core(&a), d)).collect()
        }).unwrap_or_default();
        if busy.is_empty() {
            json!({ "ok": true, "message": "Safe to unplug the dock" })
        } else {
            json!({ "ok": false, "message": format!("Windows is still using {}. Close programs and windows using it, then try again.", busy.join(" and ")) })
        }
    })
    .await
    .unwrap_or(Value::Null)
}

#[tauri::command]
fn drive_open(letter: String) -> Value {
    if letter.len() != 1 || !letter.chars().all(|c| c.is_ascii_uppercase()) {
        return json!({ "ok": false });
    }
    let ok = std::process::Command::new("explorer.exe").arg(format!("{letter}:\\")).spawn().is_ok();
    json!({ "ok": ok, "message": if ok { "" } else { "Could not open drive" } })
}

#[tauri::command]
async fn drive_bench(app: AppHandle, id: String) -> Value {
    let c = core(&app);
    let Some(d) = find_drive(&c, &id) else { return json!({ "ok": false, "message": "Drive not found" }) };
    if d["asleep"] == json!(true) {
        return json!({ "ok": false, "message": "Wake the drive first" });
    }
    // The volume with the most free space; the test needs room for its temp file.
    let vol = d["volumes"].as_array().and_then(|v| {
        v.iter().filter(|x| x["letter"].is_string()).max_by(|a, b| a["free"].as_f64().unwrap_or(0.0).total_cmp(&b["free"].as_f64().unwrap_or(0.0))).cloned()
    });
    let Some(vol) = vol else { return json!({ "ok": false, "message": "The speed test needs a volume with a drive letter" }) };
    if c.benching.swap(true, Ordering::SeqCst) {
        return json!({ "ok": false, "message": "A speed test is already running" });
    }
    let env = c.env(false);
    let letter = vol["letter"].as_str().unwrap_or("").to_string();
    let free = vol["free"].as_f64().unwrap_or(0.0);
    let kind = d["kind"].as_str().unwrap_or("").to_string();
    c.state.lock().unwrap()["benching"] = json!(id); // shown in the title bar, even after the window is reopened
    push(&app);
    let r = tauri::async_runtime::spawn_blocking(move || smart::benchmark(&env, &letter, free, &kind)).await.unwrap_or(Value::Null);
    c.benching.store(false, Ordering::SeqCst);
    c.state.lock().unwrap()["benching"] = Value::Null;
    push(&app);
    if r["ok"] == json!(true) {
        if let Some(serial) = d["serial"].as_str().filter(|s| !s.is_empty()) {
            let mut st = c.state.lock().unwrap();
            st["bench"][serial] = r.clone();
            save_json(c.bench_file.clone(), &st["bench"]);
        }
        push(&app);
    }
    r
}

/// Saves an export (CSV) to the Downloads folder and shows it in Explorer.
#[tauri::command]
fn app_save_file(app: AppHandle, name: String, content: String) -> Value {
    let safe: String = name.chars().map(|ch| if ch.is_ascii_alphanumeric() || "-_. ".contains(ch) { ch } else { '_' }).take(120).collect();
    if !safe.to_ascii_lowercase().ends_with(".csv") || safe.starts_with('.') {
        return json!({ "ok": false, "message": "Only CSV exports are allowed" });
    }
    let Ok(dir) = app.path().download_dir() else { return json!({ "ok": false, "message": "Cannot find the Downloads folder" }) };
    let path = dir.join(&safe);
    if let Err(e) = std::fs::write(&path, content) {
        return json!({ "ok": false, "message": format!("Could not save: {e}") });
    }
    let _ = std::process::Command::new("explorer.exe").arg(format!("/select,{}", path.display())).spawn();
    json!({ "ok": true, "message": format!("Saved to Downloads\\{safe}") })
}

#[tauri::command]
fn history_get(c: CoreState, serial: String) -> Value {
    let h = c.history.lock().unwrap();
    if h[&serial].is_array() { h[&serial].clone() } else { json!([]) }
}

#[tauri::command]
fn settings_get(c: CoreState) -> Value {
    c.settings.lock().unwrap().clone()
}

#[tauri::command]
fn settings_set(app: AppHandle, patch: Value) -> Value {
    let c = core(&app);
    let allowed = defaults();
    let mut changed: Vec<String> = vec![];
    {
        let mut s = c.settings.lock().unwrap();
        if let Some(p) = patch.as_object() {
            for (k, v) in p {
                if allowed.get(k).is_some() {
                    s[k] = v.clone();
                    changed.push(k.clone());
                }
            }
        }
        save_json(c.dir.join("settings.json"), &s);
    }
    if changed.iter().any(|k| k == "theme") {
        apply_theme(&app);
    }
    if changed.iter().any(|k| k == "launchAtLogin") {
        let on = c.flag("launchAtLogin");
        std::thread::spawn(move || set_autostart(on));
    }
    let s = c.settings.lock().unwrap().clone();
    s
}

#[tauri::command]
async fn app_recheck(app: AppHandle) -> Value {
    core(&app).env(true);
    tauri::async_runtime::spawn_blocking(move || refresh(&app, true)).await.unwrap_or(Value::Null)
}

#[tauri::command]
fn app_open_url(url: String) {
    if url.starts_with("https://") && !url.contains('"') {
        let _ = std::process::Command::new("explorer.exe").arg(url).spawn();
    }
}

#[tauri::command]
fn app_install_smartctl() -> Value {
    let ps = "Start-Process cmd.exe -ArgumentList '/k','winget install -e --id smartmontools.smartmontools --accept-source-agreements --accept-package-agreements & echo. & echo Done. Return to DockWatch and press Check again.'";
    std::thread::spawn(move || smart::run("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", ps], 15));
    json!({ "ok": true })
}

#[tauri::command]
async fn app_relaunch_admin(app: AppHandle) -> Value {
    let Ok(exe) = std::env::current_exe() else { return json!({ "ok": false, "message": "Cannot find the app path" }) };
    let ps = format!("Start-Process -FilePath '{}' -Verb RunAs", exe.display().to_string().replace('\'', "''"));
    let (code, _) = tauri::async_runtime::spawn_blocking(move || smart::run("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", &ps], 120))
        .await
        .unwrap_or((-1, String::new()));
    if code == 0 {
        app.exit(0);
        return json!({ "ok": true });
    }
    json!({ "ok": false, "message": "Administrator access was not granted" })
}

#[tauri::command]
fn win_minimize(window: WebviewWindow) {
    let _ = window.minimize();
}

#[tauri::command]
fn win_toggle_max(window: WebviewWindow) {
    if window.is_maximized().unwrap_or(false) {
        let _ = window.unmaximize();
    } else {
        let _ = window.maximize();
    }
}

#[tauri::command]
fn win_drag(window: WebviewWindow) {
    let _ = window.start_dragging();
}

/// Same path as Alt+F4: see the CloseRequested handler in main().
#[tauri::command]
fn win_close(window: WebviewWindow) {
    let _ = window.close();
}

// ---------------- updates ----------------

/// The NSIS installer leaves uninstall.exe next to the app; the portable exe has none, so it can't update in place.
fn is_portable() -> bool {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| !d.join("uninstall.exe").exists())).unwrap_or(true)
}

fn set_update(app: &AppHandle, v: Value) {
    core(app).state.lock().unwrap()["update"] = v;
    push(app);
}

async fn check_update(app: &AppHandle, manual: bool) -> Value {
    let c = core(app);
    if c.demo {
        return json!({ "ok": false, "message": "Updates are off in demo mode" });
    }
    if manual {
        set_update(app, json!({ "status": "checking" }));
    }
    let res = match app.updater() {
        Ok(u) => u.check().await,
        Err(e) => Err(e),
    };
    match res {
        Ok(Some(u)) => {
            set_update(app, json!({ "status": "available", "version": u.version, "notes": u.body, "checked": now_ms() }));
            if !manual {
                let mut seen = c.update_seen.lock().unwrap();
                if *seen != u.version {
                    seen.clone_from(&u.version);
                    notify(app, "DockWatch update available", &format!("Version {} is ready. Open DockWatch to install it.", u.version));
                }
            }
            json!({ "ok": true, "message": format!("DockWatch {} is available", u.version) })
        }
        Ok(None) => {
            set_update(app, json!({ "status": "current", "checked": now_ms() }));
            json!({ "ok": true, "message": "DockWatch is up to date" })
        }
        Err(e) => {
            let keep = c.state.lock().unwrap()["update"]["status"] == "available";
            if manual || !keep {
                set_update(app, json!({ "status": "error", "error": e.to_string(), "checked": now_ms() }));
            }
            json!({ "ok": false, "message": "Couldn't reach GitHub to check for updates" })
        }
    }
}

#[tauri::command]
async fn update_check(app: AppHandle) -> Value {
    check_update(&app, true).await
}

#[tauri::command]
async fn update_install(app: AppHandle) -> Value {
    if core(&app).demo {
        return json!({ "ok": false, "message": "Updates are off in demo mode" });
    }
    if is_portable() {
        app_open_url(format!("{RELEASES}/latest"));
        return json!({ "ok": true, "message": "Opened the download page: the portable app can't update itself" });
    }
    let upd = match app.updater() {
        Ok(u) => u.check().await,
        Err(e) => Err(e),
    };
    let upd = match upd {
        Ok(Some(u)) => u,
        Ok(None) => return json!({ "ok": false, "message": "DockWatch is already up to date" }),
        Err(_) => return json!({ "ok": false, "message": "Couldn't reach GitHub to download the update" }),
    };
    let version = upd.version.clone();
    set_update(&app, json!({ "status": "downloading", "version": version, "progress": 0 }));
    let (a2, v2) = (app.clone(), version.clone());
    let (mut got, mut last) = (0u64, 0u64);
    let res = upd
        .download_and_install(
            move |n, total| {
                got += n as u64;
                if let Some(t) = total.filter(|t| *t > 0) {
                    let pct = (got * 100 / t).min(100);
                    if pct != last {
                        last = pct;
                        set_update(&a2, json!({ "status": "downloading", "version": v2, "progress": pct }));
                    }
                }
            },
            || {},
        )
        .await;
    match res {
        // On Windows the installer takes over and this process exits; elsewhere restart into the new version.
        Ok(()) => app.restart(),
        Err(e) => {
            set_update(&app, json!({ "status": "available", "version": version }));
            json!({ "ok": false, "message": format!("Update failed: {e}") })
        }
    }
}

fn start_update_checks(app: AppHandle) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(20)); // let the first scan finish first
        loop {
            if core(&app).flag("autoUpdate") {
                tauri::async_runtime::block_on(check_update(&app, false));
            }
            std::thread::sleep(Duration::from_secs(6 * 3600));
        }
    });
}

// ---------------- self-test watch ----------------

/// Follows running self-tests from the Rust side, so progress survives closing the window
/// and a finished test is announced even when DockWatch is only in the tray.
fn start_test_watch(app: AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(15));
        let c = core(&app);
        // Pick up tests the app didn't start (started before launch, or by another tool).
        let found: Vec<(String, String)> = c.state.lock().unwrap()["drives"].as_array().map(|a| {
            a.iter()
                .filter(|d| d["selfTest"]["status"]["value"].as_i64().is_some_and(|v| v >> 4 == 15))
                .map(|d| (s(&d["id"]), display_name(&c, d)))
                .collect()
        }).unwrap_or_default();
        {
            let mut w = c.watch_tests.lock().unwrap();
            for (id, model) in found {
                w.entry(id).or_insert((model, String::new()));
            }
        }
        let watched: Vec<(String, (String, String))> = c.watch_tests.lock().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        if watched.is_empty() {
            continue;
        }
        let env = c.env(false);
        let mut finished = false;
        for (id, (model, kind)) in watched {
            let mut st = smart::self_test_status(&env, &id);
            if st["running"] == json!(true) {
                st["kind"] = json!(kind);
                c.state.lock().unwrap()["tests"][&id] = st;
                continue;
            }
            c.watch_tests.lock().unwrap().remove(&id);
            if let Some(t) = c.state.lock().unwrap()["tests"].as_object_mut() {
                t.remove(&id);
            }
            finished = true;
            // The open, focused window already shows a toast; otherwise tell Windows.
            let watching = main_window(&app).is_some_and(|w| w.is_focused().unwrap_or(false));
            if !watching {
                let result = st["text"].as_str().unwrap_or("finished");
                notify(&app, "Self-test finished", &format!("{model}: {result}"));
            }
        }
        push(&app);
        if finished {
            refresh(&app, false);
        }
    });
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

// ---------------- background loop ----------------

fn start_scheduler(app: AppHandle) {
    std::thread::spawn(move || {
        let mut last_poll = Instant::now();
        let mut last_sig: Option<String> = None;
        let mut tick = 0u64;
        loop {
            std::thread::sleep(Duration::from_secs(1));
            tick += 1;
            let c = core(&app);
            let minutes = c.setting("pollMinutes").as_u64().unwrap_or(5).max(1);
            if last_poll.elapsed() >= Duration::from_secs(minutes * 60) {
                last_poll = Instant::now();
                refresh(&app, false);
                continue;
            }
            if tick.is_multiple_of(8) && !c.scanning.load(Ordering::SeqCst) {
                let env = c.env(false);
                let sig = smart::scan_signature(&env);
                if last_sig.as_ref().is_some_and(|s| *s != sig) {
                    std::thread::sleep(Duration::from_millis(2500)); // let Windows mount the volume
                    refresh(&app, false);
                    last_poll = Instant::now();
                }
                last_sig = Some(sig);
            }
        }
    });
}

fn main() {
    let demo = std::env::args().any(|a| a == "--demo") || std::env::var("DOCKWATCH_DEMO").as_deref() == Ok("1");
    let hidden = std::env::args().any(|a| a == "--hidden");

    tauri::Builder::default()
        // Must be first: a second launch (e.g. autostart + manual) focuses the running window instead.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_window(app)))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            let handle = app.handle().clone();
            let dir = app.path().app_data_dir().unwrap_or_else(|_| std::env::temp_dir().join("DockWatch"));
            let settings = load_json(&dir.join("settings.json"), defaults());
            let history_file = dir.join(if demo { "history-demo.json" } else { "history.json" });
            let history = load_json(&history_file, json!({}));
            let bench_file = dir.join(if demo { "bench-demo.json" } else { "bench.json" });
            let bench = load_json(&bench_file, json!({}));
            app.manage(Arc::new(Core {
                demo,
                resource_dir: app.path().resource_dir().ok(),
                dir,
                history_file,
                env: Mutex::new(None),
                state: Mutex::new(json!({ "drives": [], "lastScan": null, "scanning": true, "error": null, "env": null, "bench": bench,
                    "app": { "version": app.package_info().version.to_string(), "portable": is_portable() }, "update": null, "tests": {} })),
                settings: Mutex::new(settings),
                history: Mutex::new(history),
                bench_file,
                benching: AtomicBool::new(false),
                memo: Mutex::new(HashMap::new()),
                prev_serials: Mutex::new(None),
                scanning: AtomicBool::new(false),
                tray_hint: AtomicBool::new(false),
                update_seen: Mutex::new(String::new()),
                watch_tests: Mutex::new(HashMap::new()),
            }));
            build_tray(&handle)?;
            // Started hidden (logon task): tray only, no WebView2 until the user opens the window.
            if !hidden {
                if let Some(w) = create_window(&handle) {
                    let _ = w.show();
                }
            }
            let h2 = handle.clone();
            std::thread::spawn(move || refresh(&h2, true));
            if !demo {
                start_update_checks(handle.clone());
            }
            start_test_watch(handle.clone());
            start_scheduler(handle);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { .. } = event {
                let app = window.app_handle();
                if core(app).flag("minimizeToTray") {
                    tray_hint(app); // the window closes and frees its WebView2; RunEvent::ExitRequested keeps the app alive
                } else {
                    app.exit(0);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            state_get, scan_now, drive_selftest, drive_teststatus, drive_aborttest, drive_standby, drive_eject, dock_eject, drive_open,
            drive_bench, app_save_file, history_get, settings_get, settings_set, app_recheck, app_open_url, app_install_smartctl, app_relaunch_admin,
            update_check, update_install,
            win_minimize, win_toggle_max, win_drag, win_close
        ])
        .build(tauri::generate_context!())
        .expect("error while building DockWatch")
        .run(|_app, event| {
            // Last window closed: keep running in the tray. A real quit (tray menu, app.exit) carries a code.
            if let tauri::RunEvent::ExitRequested { code: None, api, .. } = event {
                api.prevent_exit();
            }
        });
}
