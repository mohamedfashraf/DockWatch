//! smartctl wrapper: discovery, parsing, health scoring and drive actions.

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Env {
    pub demo: bool,
    pub smartctl: Option<String>,
    pub version: Option<String>,
    pub admin: bool,
}

impl Env {
    pub fn to_json(&self) -> Value {
        json!({
            "demo": self.demo,
            "smartctl": self.smartctl,
            "version": self.version,
            "admin": self.admin,
            "platform": if cfg!(windows) { "win32" } else { std::env::consts::OS },
        })
    }
}

// ---------------- process helpers ----------------

/// Run a program hidden, with a timeout. Returns (exit code, stdout).
pub fn run(prog: &str, args: &[&str], timeout_secs: u64) -> (i32, String) {
    let mut cmd = Command::new(prog);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => return (-1, String::new()),
    };
    let mut stdout = child.stdout.take().expect("piped stdout");
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    });
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code().unwrap_or(-1),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break -1;
            }
        }
    };
    (code, reader.join().unwrap_or_default())
}

fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

fn arr(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a.clone(),
        Value::Null => vec![],
        other => vec![other.clone()],
    }
}

fn s(v: &Value) -> String {
    match v {
        Value::String(x) => x.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

// ---------------- environment ----------------

fn find_smartctl(resource_dir: Option<&Path>) -> Option<String> {
    let exe = if cfg!(windows) { "smartctl.exe" } else { "smartctl" };
    let mut cands: Vec<PathBuf> = vec![];
    if let Some(r) = resource_dir {
        cands.push(r.join("smartctl").join(exe));
    }
    if cfg!(windows) {
        for var in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Ok(base) = std::env::var(var) {
                cands.push(PathBuf::from(base).join("smartmontools").join("bin").join(exe));
            }
        }
        cands.push(PathBuf::from(r"C:\Program Files\smartmontools\bin\smartctl.exe"));
        if let Ok(home) = std::env::var("USERPROFILE") {
            cands.push(PathBuf::from(home).join(r"scoop\apps\smartmontools\current\bin").join(exe));
        }
        cands.push(PathBuf::from(r"C:\ProgramData\chocolatey\bin\smartctl.exe"));
    } else {
        for p in ["/usr/sbin/smartctl", "/usr/local/sbin/smartctl", "/opt/homebrew/sbin/smartctl", "/opt/homebrew/bin/smartctl"] {
            cands.push(PathBuf::from(p));
        }
    }
    if let Some(found) = cands.into_iter().find(|p| p.is_file()) {
        return Some(found.to_string_lossy().into_owned());
    }
    let (code, out) = run(if cfg!(windows) { "where" } else { "which" }, &["smartctl"], 10);
    if code == 0 {
        return out.lines().map(str::trim).find(|l| !l.is_empty()).map(String::from);
    }
    None
}

fn is_admin() -> bool {
    if cfg!(windows) {
        run("net", &["session"], 10).0 == 0
    } else {
        run("id", &["-u"], 5).1.trim() == "0"
    }
}

pub fn detect_env(demo: bool, resource_dir: Option<&Path>) -> Env {
    if demo {
        return Env { demo, smartctl: Some("demo".into()), version: Some("7.4 (demo)".into()), admin: true };
    }
    let smartctl = find_smartctl(resource_dir);
    let version = smartctl.as_ref().and_then(|p| {
        let v = parse(&run(p, &["-j", "--version"], 15).1);
        v["smartctl"]["version"].as_array().map(|a| a.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("."))
    });
    Env { demo, smartctl, version, admin: is_admin() }
}

fn smart(env: &Env, args: &[&str], timeout: u64) -> (i32, Value, String) {
    let Some(bin) = env.smartctl.as_deref() else { return (-1, Value::Null, String::new()) };
    let mut a: Vec<&str> = args.to_vec();
    a.push("-j");
    let (code, out) = run(bin, &a, timeout);
    (code, parse(&out), out)
}

// ---------------- Windows disk / volume mapping ----------------

const PS_DISKS: &str = r#"$ErrorActionPreference='SilentlyContinue'
$disks = @(Get-Disk | ForEach-Object { [pscustomobject]@{ n=[int]$_.Number; name="$($_.FriendlyName)"; bus="$($_.BusType)"; serial=("$($_.SerialNumber)").Trim(); size=[double]$_.Size; path="$($_.Path)" } })
$parts = @(Get-Partition | Where-Object { $_.DriveLetter } | ForEach-Object { [pscustomobject]@{ n=[int]$_.DiskNumber; l="$($_.DriveLetter)" } })
$vols = @(Get-Volume | Where-Object { $_.DriveLetter } | ForEach-Object { [pscustomobject]@{ l="$($_.DriveLetter)"; label="$($_.FileSystemLabel)"; fs="$($_.FileSystem)"; size=[double]$_.Size; free=[double]$_.SizeRemaining } })
$io = @(Get-CimInstance Win32_PerfRawData_PerfDisk_PhysicalDisk | Where-Object { $_.Name -ne '_Total' } | ForEach-Object { [pscustomobject]@{ n=[int](($_.Name -split ' ')[0]); ops=[double]$_.DiskReadsPerSec + [double]$_.DiskWritesPerSec } })
[pscustomobject]@{ disks=$disks; parts=$parts; vols=$vols; io=$io } | ConvertTo-Json -Depth 5 -Compress"#;

struct WinDisk {
    n: i64,
    bus: String,
    name: String,
    // Multi-bay USB bridges (the SSK dock) expose each bay as a LUN: the path ends in &000000, &000001, ...
    lun: Option<i64>,
    serial: String,
    volumes: Vec<Value>,
    // Reads + writes Windows has sent to the disk since boot (performance counters; reading them never touches the drive)
    io: Option<f64>,
}

fn bus_name(v: &Value) -> String {
    let raw = s(v);
    match raw.parse::<u32>() {
        Ok(n) => match n {
            1 => "SCSI", 2 => "ATAPI", 3 => "ATA", 4 => "1394", 7 => "USB", 8 => "RAID", 9 => "iSCSI", 10 => "SAS",
            11 => "SATA", 12 => "SD", 13 => "MMC", 14 => "Virtual", 15 => "VHD", 16 => "Spaces", 17 => "NVMe", _ => "Unknown",
        }
        .to_string(),
        Err(_) => if raw.is_empty() { "Unknown".into() } else { raw },
    }
}

// \\?\scsi#disk&ven_ssk&prod_#7&8a2dfd1&0&000001#{...} -> Some(1)
fn lun_of(path: &str) -> Option<i64> {
    let inst = path.split('#').nth(2)?;
    inst.rsplit('&').next()?.parse().ok()
}

fn windows_disks() -> Vec<WinDisk> {
    if !cfg!(windows) {
        return vec![];
    }
    let (_, out) = run("powershell.exe", &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", PS_DISKS], 30);
    let j = parse(&out);
    let vols = arr(&j["vols"]);
    let parts = arr(&j["parts"]);
    let io = arr(&j["io"]);
    arr(&j["disks"])
        .iter()
        .map(|d| {
            let n = d["n"].as_i64().unwrap_or(-1);
            let volumes = parts
                .iter()
                .filter(|p| p["n"].as_i64() == Some(n))
                .map(|p| {
                    let l = s(&p["l"]).to_uppercase();
                    let v = vols.iter().find(|x| s(&x["l"]).to_uppercase() == l).cloned().unwrap_or(Value::Null);
                    json!({ "letter": l, "label": s(&v["label"]), "fs": s(&v["fs"]),
                            "size": v["size"].as_f64().unwrap_or(0.0), "free": v["free"].as_f64().unwrap_or(0.0) })
                })
                .collect();
            WinDisk { n, bus: bus_name(&d["bus"]), name: s(&d["name"]).trim().to_string(), lun: lun_of(&s(&d["path"])), serial: s(&d["serial"]), volumes,
                io: io.iter().find(|x| x["n"].as_i64() == Some(n)).and_then(|x| x["ops"].as_f64()) }
        })
        .collect()
}

// ---------------- parked (spun-down) drives ----------------
// USB bridges like the SSK dock's JMS561 answer the power-mode check themselves ("active") even when the drive is
// spun down, so `-n standby` cannot protect a sleeping drive behind them, and the next SMART read wakes it.
// After DockWatch spins a drive down it parks it: no command is sent to it until the user wakes it, or Windows'
// own I/O counter for that disk moves (a program used the drive, so it is awake anyway).
fn parked() -> &'static Mutex<HashMap<String, f64>> {
    static P: OnceLock<Mutex<HashMap<String, f64>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}
fn woke_at() -> &'static Mutex<HashMap<String, u64>> {
    static W: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    W.get_or_init(|| Mutex::new(HashMap::new()))
}
fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}
/// Windows' read + write count for one disk, or None when unknown.
fn disk_io(n: i64) -> Option<f64> {
    if !cfg!(windows) {
        return None;
    }
    let ps = format!("$p = Get-CimInstance Win32_PerfRawData_PerfDisk_PhysicalDisk | Where-Object {{ ($_.Name -split ' ')[0] -eq '{n}' }} | Select-Object -First 1; if ($p) {{ [double]$p.DiskReadsPerSec + [double]$p.DiskWritesPerSec }}");
    let (_, out) = run("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", &ps], 20);
    out.trim().parse().ok()
}
pub fn unpark(id: &str) {
    if let Ok((name, _)) = split_id(id) {
        parked().lock().unwrap().remove(&name);
    }
}

/// /dev/sda -> 0, /dev/sdb -> 1, /dev/sdaa -> 26, /dev/pd3 -> 3
fn disk_index(name: &str) -> Option<i64> {
    if let Some(rest) = name.strip_prefix("/dev/sd") {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_lowercase()) {
            let n = rest.chars().fold(0i64, |acc, c| acc * 26 + (c as i64 - 96));
            return Some(n - 1);
        }
    }
    name.strip_prefix("/dev/pd").and_then(|r| r.parse().ok())
}

// ---------------- parsing ----------------

fn attr_raw(attrs: &[Value], ids: &[i64]) -> Value {
    for id in ids {
        if let Some(a) = attrs.iter().find(|a| a["id"].as_i64() == Some(*id)) {
            if a["raw"].is_number() {
                return a["raw"].clone();
            }
        }
    }
    Value::Null
}

fn normalize(j: &Value, name: &str, typ: &str) -> Value {
    let nv = &j["nvme_smart_health_information_log"];
    let is_nvme = j["device"]["protocol"] == "NVMe" || !nv.is_null();
    let attrs: Vec<Value> = arr(&j["ata_smart_attributes"]["table"])
        .iter()
        .map(|a| {
            json!({
                "id": a["id"], "name": s(&a["name"]).replace('_', " "), "value": a["value"], "worst": a["worst"],
                "thresh": a["thresh"], "raw": a["raw"]["value"], "rawStr": s(&a["raw"]["string"]),
                "prefail": a["flags"]["prefailure"].as_bool().unwrap_or(false), "failed": s(&a["when_failed"]),
            })
        })
        .collect();
    let st = &j["ata_smart_data"]["self_test"];
    let ata_log = arr(&j["ata_smart_self_test_log"]["standard"]["table"]);
    let log: Vec<Value> = if !ata_log.is_empty() {
        ata_log
            .iter()
            .map(|e| json!({ "type": e["type"]["string"], "result": e["status"]["string"],
                             "passed": e["status"]["passed"].as_bool() != Some(false), "hours": e["lifetime_hours"] }))
            .collect()
    } else {
        arr(&j["nvme_self_test_log"]["table"])
            .iter()
            .map(|e| json!({ "type": e["self_test_code"]["string"], "result": e["self_test_result"]["string"],
                             "passed": e["self_test_result"]["value"].as_i64().unwrap_or(0) == 0, "hours": e["power_on_hours"] }))
            .collect()
    };
    let rotation = &j["rotation_rate"];
    let kind = if is_nvme {
        "NVMe"
    } else if rotation.as_i64() == Some(0) {
        "SSD"
    } else if rotation.is_number() {
        "HDD"
    } else {
        "Drive"
    };
    let model = [&j["model_name"], &j["model_family"]].iter().map(|v| s(v)).find(|x| !x.is_empty()).unwrap_or_else(|| "Unknown drive".into());
    let first = |a: &Value, b: &Value| if a.is_null() { b.clone() } else { a.clone() };

    let mut d = json!({
        "id": format!("{name}|{typ}"), "device": name, "type": typ,
        "protocol": if is_nvme { "NVMe".to_string() } else { let p = s(&j["device"]["protocol"]); if p.is_empty() { "ATA".into() } else { p } },
        "model": model, "family": s(&j["model_family"]), "serial": s(&j["serial_number"]), "firmware": s(&j["firmware_version"]),
        "capacity": first(&j["user_capacity"]["bytes"], &j["nvme_total_capacity"]),
        "rotation": rotation, "kind": kind, "formFactor": s(&j["form_factor"]["name"]), "sata": s(&j["sata_version"]["string"]),
        "link": s(&j["interface_speed"]["current"]["string"]),
        "smartPassed": j["smart_status"]["passed"], "smartEnabled": j["smart_support"]["enabled"],
        "temp": first(&j["temperature"]["current"], &nv["temperature"]),
        "powerOnHours": first(&j["power_on_time"]["hours"], &nv["power_on_hours"]),
        "powerCycles": first(&j["power_cycle_count"], &nv["power_cycles"]),
        "attrs": attrs,
        "nvme": nv,
        "selfTest": {
            "status": if st["status"].is_null() { Value::Null } else {
                json!({ "value": st["status"]["value"], "text": st["status"]["string"], "remaining": st["status"]["remaining_percent"] }) },
            "polling": st["polling_minutes"],
            "log": log.into_iter().take(21).collect::<Vec<_>>(),
        },
        "asleep": false,
        "volumes": [],
    });
    d["realloc"] = attr_raw(&attrs, &[5]);
    d["pending"] = attr_raw(&attrs, &[197]);
    d["uncorrectable"] = attr_raw(&attrs, &[198, 187]);
    d["crc"] = attr_raw(&attrs, &[199]);
    d["health"] = assess(&d);
    d
}

pub fn assess(d: &Value) -> Value {
    let mut score: f64 = 100.0;
    let mut issues: Vec<String> = vec![];
    let num = |k: &str| d[k].as_f64().unwrap_or(0.0);
    let plural = |n: f64, w: &str| format!("{} {}{}", n as i64, w, if n == 1.0 { "" } else { "s" });

    if d["smartPassed"] == Value::Bool(false) {
        score = score.min(5.0);
        issues.push("SMART overall self-assessment FAILED — back up now".into());
    }
    let attrs = arr(&d["attrs"]);
    let failing: Vec<String> = attrs.iter().filter(|a| a["failed"] == "now").map(|a| s(&a["name"])).collect();
    if !failing.is_empty() {
        score = score.min(15.0);
        issues.push(format!("Failing attribute: {}", failing.join(", ")));
    }
    let realloc = num("realloc");
    if realloc > 0.0 {
        score -= if realloc > 200.0 { 45.0 } else if realloc > 50.0 { 30.0 } else { 15.0 };
        issues.push(plural(realloc, "reallocated sector"));
    }
    let pending = num("pending");
    if pending > 0.0 {
        score -= if pending > 20.0 { 40.0 } else { 25.0 };
        issues.push(format!("{} (unstable)", plural(pending, "pending sector")));
    }
    let unc = num("uncorrectable");
    if unc > 0.0 {
        score -= 20.0;
        issues.push(plural(unc, "uncorrectable error"));
    }
    let crc = num("crc");
    if crc > 0.0 {
        score -= 3.0;
        issues.push(format!("{} CRC errors (usually cable / dock connection, not the disk)", crc as i64));
    }
    if d["kind"] == "SSD" {
        if let Some(life) = attrs.iter().find(|a| matches!(a["id"].as_i64(), Some(231 | 233 | 202 | 177 | 169))) {
            if let Some(v) = life["value"].as_f64() {
                if v < 50.0 {
                    score -= ((50.0 - v) / 2.0).round() + 10.0;
                    issues.push(format!("SSD life remaining ~{}%", v as i64));
                }
            }
        }
    }
    let nv = &d["nvme"];
    if !nv.is_null() {
        if nv["critical_warning"].as_i64().unwrap_or(0) != 0 {
            score = score.min(20.0);
            issues.push("NVMe critical warning flag set".into());
        }
        let used = nv["percentage_used"].as_f64().unwrap_or(0.0);
        if used > 50.0 {
            score -= ((used - 50.0) / 2.0).round() + 5.0;
            issues.push(format!("{}% of rated endurance used", used as i64));
        }
        let media = nv["media_errors"].as_f64().unwrap_or(0.0);
        if media > 0.0 {
            score -= 20.0;
            issues.push(format!("{} media errors", media as i64));
        }
        if let (Some(sp), Some(th)) = (nv["available_spare"].as_f64(), nv["available_spare_threshold"].as_f64()) {
            if sp <= th {
                score = score.min(20.0);
                issues.push("Available spare below threshold".into());
            }
        }
    }
    if let Some(t) = d["temp"].as_f64() {
        if t >= 60.0 {
            score -= 10.0;
            issues.push(format!("Running hot ({}°C)", t as i64));
        } else if t >= 55.0 {
            score -= 5.0;
            issues.push(format!("Warm ({}°C)", t as i64));
        }
    }
    if let Some(last) = d["selfTest"]["log"].get(0) {
        if last["passed"] == Value::Bool(false) {
            score -= 20.0;
            issues.push(format!("Last self-test: {}", s(&last["result"])));
        }
    }
    let score = score.clamp(0.0, 100.0).round() as i64;
    // Any bad sector means the disk is degrading: never call it plain "Healthy", whatever the score.
    let level = if score >= 85 && realloc == 0.0 && pending == 0.0 { "good" } else if score >= 60 { "warn" } else { "bad" };
    let label = match level { "good" => "Healthy", "warn" => "Needs attention", _ => "At risk" };
    json!({ "score": score, "level": level, "issues": issues, "label": label })
}

enum Read_ {
    Asleep,
    Partial(Value),
    Full(Value),
    Nothing,
}

fn read_drive(env: &Env, name: &str, typ: &str, no_wake: bool) -> Read_ {
    let mut args = vec![];
    if no_wake {
        args.extend(["-n", "standby"]);
    }
    args.extend(["-a", "-d", typ, name]);
    let (_, j, raw) = smart(env, &args, 90);
    let msgs: String = arr(&j["smartctl"]["messages"]).iter().map(|m| s(&m["string"])).collect::<Vec<_>>().join(" ");
    let txt = format!("{msgs} {raw}").to_uppercase();
    if (txt.contains("STANDBY") || txt.contains("SLEEP")) && j["model_name"].is_null() {
        return Read_::Asleep;
    }
    if j["model_name"].is_null() && j["serial_number"].is_null() && j["model_family"].is_null() {
        return Read_::Nothing;
    }
    let has_data = !j["ata_smart_attributes"].is_null() || !j["nvme_smart_health_information_log"].is_null() || !j["smart_status"].is_null();
    let d = normalize(&j, name, typ);
    if has_data { Read_::Full(d) } else { Read_::Partial(d) }
}

fn valid_name(n: &str) -> bool {
    n.starts_with("/dev/") && n.len() > 5 && n[5..].chars().all(|c| c.is_ascii_alphanumeric())
}
fn valid_type(t: &str) -> bool {
    !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric() || c == ',')
}

fn known_devs() -> &'static Mutex<Vec<Value>> {
    static KNOWN: OnceLock<Mutex<Vec<Value>>> = OnceLock::new();
    KNOWN.get_or_init(|| Mutex::new(vec![]))
}

pub fn collect(env: &Env, no_wake: bool) -> Vec<Value> {
    if env.demo {
        return demo::drives();
    }
    // `--scan-open` opens and identifies every drive, which can spin up a sleeping disk behind the dock's USB bridge.
    // Background reads (no_wake) reuse the devices and types found by the last full scan while the same devices are
    // present, so a sleeping drive only gets `-n standby` (a power-mode check that does not wake it).
    let reuse = no_wake && {
        let cached: HashSet<String> = known_devs().lock().unwrap().iter().map(|d| s(&d["name"])).collect();
        let (_, plain, _) = smart(env, &["--scan"], 20);
        let now: HashSet<String> = arr(&plain["devices"]).iter().map(|d| s(&d["name"])).collect();
        !cached.is_empty() && cached == now
    };
    let devs: Vec<Value> = if reuse {
        known_devs().lock().unwrap().clone()
    } else {
        let (_, scan, _) = smart(env, &["--scan-open"], 60);
        arr(&scan["devices"]).into_iter().filter(|d| valid_name(&s(&d["name"]))).collect()
    };
    let win = windows_disks();
    // A drive that was unplugged or ejected is no longer parked (Windows restarts its counters when it comes back).
    parked().lock().unwrap().retain(|k, _| devs.iter().any(|d| s(&d["name"]) == *k));
    let mut out: Vec<Value> = vec![];
    let mut serials: HashSet<String> = HashSet::new();

    for dev in &devs {
        let name = s(&dev["name"]);
        let own = s(&dev["type"]);
        let park = parked().lock().unwrap().get(&name).copied();
        if let Some(at) = park {
            let now = disk_index(&name).and_then(|i| win.iter().find(|w| w.n == i)).and_then(|w| w.io);
            if now.is_none_or(|v| v <= at) {
                let t = if valid_type(&own) { own.clone() } else { "sat".into() };
                out.push(json!({ "id": format!("{name}|{t}"), "device": name, "type": t, "asleep": true, "parked": true }));
                continue;
            }
            parked().lock().unwrap().remove(&name);
            woke_at().lock().unwrap().insert(name.clone(), now_ms());
        }
        let mut tries: Vec<String> = vec![if valid_type(&own) { own.clone() } else { "auto".into() }];
        if dev["protocol"] != "NVMe" {
            for t in ["sat", "usbjmicron,0", "usbjmicron,1", "usbasm1352r,0", "usbasm1352r,1"] {
                if !tries.iter().any(|x| x == t) {
                    tries.push(t.into());
                }
            }
        }
        let mut got = 0;
        let mut partial: Option<Value> = None;
        let mut multi: Option<&str> = None;
        for t in &tries {
            let port1 = t.ends_with(",1");
            if got > 0 && !(port1 && multi.is_some_and(|m| t.starts_with(m))) {
                continue;
            }
            if got == 0 && port1 {
                continue;
            }
            match read_drive(env, &name, t, no_wake) {
                Read_::Nothing => continue,
                Read_::Partial(p) => {
                    partial.get_or_insert(p);
                    continue;
                }
                Read_::Asleep => {
                    out.push(json!({ "id": format!("{name}|{t}"), "device": name, "type": t, "asleep": true }));
                    got += 1;
                    break;
                }
                Read_::Full(d) => {
                    let serial = s(&d["serial"]);
                    if !serial.is_empty() && serials.contains(&serial) {
                        if got > 0 { continue; }
                        got += 1;
                        break;
                    }
                    if !serial.is_empty() {
                        serials.insert(serial);
                    }
                    out.push(d);
                    got += 1;
                    if t.starts_with("usbjmicron,0") {
                        multi = Some("usbjmicron");
                    } else if t.starts_with("usbasm1352r,0") {
                        multi = Some("usbasm1352r");
                    } else {
                        break;
                    }
                }
            }
        }
        if got == 0 {
            if let Some(mut p) = partial {
                if !serials.contains(&s(&p["serial"])) {
                    p["health"] = json!({ "score": null, "level": "unknown", "issues": ["Dock did not pass SMART data through"], "label": "No SMART data" });
                    out.push(p);
                }
            }
        }
    }

    // Remember which type worked for each device, for the next background read.
    let resolved: Vec<Value> = devs
        .iter()
        .map(|dev| {
            let name = s(&dev["name"]);
            match out.iter().find(|d| s(&d["device"]) == name) {
                Some(d) => json!({ "name": name, "type": d["type"], "protocol": dev["protocol"] }),
                None => dev.clone(),
            }
        })
        .collect();
    *known_devs().lock().unwrap() = resolved;

    for d in out.iter_mut() {
        let name = s(&d["device"]);
        let serial = s(&d["serial"]);
        let mut wd = disk_index(&name).and_then(|i| win.iter().find(|w| w.n == i));
        if !serial.is_empty() {
            if let Some(m) = win.iter().find(|w| !w.serial.is_empty() && (w.serial == serial || w.serial.contains(&serial))) {
                wd = Some(m);
            }
        }
        if let Some(w) = wd {
            d["bus"] = json!(w.bus);
            d["diskNumber"] = json!(w.n);
            if w.bus == "USB" {
                if let Some(l) = w.lun {
                    d["bay"] = json!(l + 1);
                }
                if !w.name.is_empty() {
                    d["dock"] = json!(w.name);
                }
            }
            d["volumes"] = json!(w.volumes);
        }
        let is_usb = match d["bus"].as_str() {
            Some(b) => b == "USB",
            None => {
                let t = s(&d["type"]);
                t.contains("usb") || t.contains("sat")
            }
        };
        d["isUsb"] = json!(is_usb);
        if let Some(&t) = woke_at().lock().unwrap().get(&name) {
            if now_ms().saturating_sub(t) < 3_600_000 && d["asleep"] != json!(true) {
                d["wokeAt"] = json!(t); // spun down by DockWatch, then woken by Windows or a program using the drive
            }
        }
        if d["volumes"].is_null() {
            d["volumes"] = json!([]);
        }
    }
    out.sort_by(|a, b| {
        let ua = a["isUsb"].as_bool().unwrap_or(false);
        let ub = b["isUsb"].as_bool().unwrap_or(false);
        ub.cmp(&ua)
            .then_with(|| a["bay"].as_i64().unwrap_or(99).cmp(&b["bay"].as_i64().unwrap_or(99)))
            .then_with(|| s(&a["device"]).cmp(&s(&b["device"])))
    });
    out
}

pub fn scan_signature(env: &Env) -> String {
    if env.demo {
        return "demo".into();
    }
    if env.smartctl.is_none() {
        return String::new();
    }
    let (_, j, _) = smart(env, &["--scan"], 20);
    let mut v: Vec<String> = arr(&j["devices"]).iter().map(|d| format!("{}:{}", s(&d["name"]), s(&d["type"]))).collect();
    v.sort();
    v.join(",")
}

pub fn split_id(id: &str) -> Result<(String, String), String> {
    let (name, typ) = id.split_once('|').ok_or("Invalid drive id")?;
    if !valid_name(name) || !valid_type(typ) {
        return Err("Invalid drive id".into());
    }
    Ok((name.into(), typ.into()))
}

fn ok(message: impl Into<String>) -> Value {
    json!({ "ok": true, "message": message.into() })
}
fn fail(message: impl Into<String>) -> Value {
    json!({ "ok": false, "message": message.into() })
}

pub fn start_self_test(env: &Env, id: &str, kind: &str) -> Value {
    if env.demo {
        return demo::start_test(id, kind);
    }
    let Ok((name, typ)) = split_id(id) else { return fail("Invalid drive id") };
    let k = if kind == "long" { "long" } else { "short" };
    let (_, j, _) = smart(env, &["-t", k, "-d", &typ, &name], 60);
    let exit = j["smartctl"]["exit_status"].as_i64().unwrap_or(1);
    if !j.is_null() && exit & 0b11 == 0 {
        ok(if k == "long" { "Extended self-test started" } else { "Short self-test started" })
    } else {
        let msgs: Vec<String> = arr(&j["smartctl"]["messages"]).iter().map(|m| s(&m["string"])).collect();
        fail(if msgs.is_empty() { "Drive refused the self-test command".into() } else { msgs.join(" ") })
    }
}

pub fn self_test_status(env: &Env, id: &str) -> Value {
    if env.demo {
        return demo::test_status(id);
    }
    let Ok((name, typ)) = split_id(id) else { return json!({ "running": false }) };
    let (_, j, _) = smart(env, &["-c", "-l", "selftest", "-d", &typ, &name], 60);
    let st = &j["ata_smart_data"]["self_test"]["status"];
    if !st.is_null() {
        let running = st["value"].as_i64().unwrap_or(0) >> 4 == 15;
        return json!({ "running": running, "remaining": if running { st["remaining_percent"].clone() } else { json!(0) }, "text": st["string"] });
    }
    let op = &j["nvme_self_test_log"]["current_self_test_operation"];
    if !op.is_null() {
        let running = op["value"].as_i64().unwrap_or(0) != 0;
        let done = j["nvme_self_test_log"]["current_self_test_completion_percent"].as_i64().unwrap_or(0);
        return json!({ "running": running, "remaining": if running { 100 - done } else { 0 }, "text": op["string"] });
    }
    json!({ "running": false })
}

pub fn abort_self_test(env: &Env, id: &str) -> Value {
    if env.demo {
        return demo::abort_test(id);
    }
    let Ok((name, typ)) = split_id(id) else { return fail("Invalid drive id") };
    smart(env, &["-X", "-d", &typ, &name], 30);
    ok("Self-test aborted")
}

pub fn standby(env: &Env, id: &str) -> Value {
    if env.demo {
        return ok("Drive spun down (demo)");
    }
    let Ok((name, typ)) = split_id(id) else { return fail("Invalid drive id") };
    let (code, _, _) = smart(env, &["-s", "standby,now", "-d", &typ, &name], 30);
    if code >= 0 && code & 0b11 == 0 {
        // Counter first read after the command: Windows' own flush right at spin-down doesn't count as a wake.
        std::thread::sleep(Duration::from_millis(1500));
        let io = disk_index(&name).and_then(disk_io).unwrap_or(f64::MAX);
        parked().lock().unwrap().insert(name.clone(), io);
        woke_at().lock().unwrap().remove(&name);
        ok("Drive spun down. DockWatch leaves it alone until you wake it or a program uses it")
    } else {
        fail("This drive / dock refused the standby command")
    }
}

// Safe removal through the Plug and Play manager, the same call "Safely Remove Hardware" makes. Windows flushes the
// cache, dismounts the volumes and powers the device down, or refuses with a veto reason (e.g. a program has a file open).
// One bay: remove that disk's device node. Whole dock: eject the USB device the disks hang off (both bays at once).
const PS_EJECT: &str = r#"$ErrorActionPreference='Stop'
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices; using System.Text;
public static class DWEject {
  [DllImport("cfgmgr32.dll", CharSet=CharSet.Unicode)] static extern int CM_Locate_DevNodeW(out uint dn, string id, int flags);
  [DllImport("cfgmgr32.dll")] static extern int CM_Get_Parent(out uint p, uint dn, int flags);
  [DllImport("cfgmgr32.dll", CharSet=CharSet.Unicode)] static extern int CM_Request_Device_EjectW(uint dn, out int veto, StringBuilder name, int len, int flags);
  [DllImport("cfgmgr32.dll", CharSet=CharSet.Unicode)] static extern int CM_Query_And_Remove_SubTreeW(uint dn, out int veto, StringBuilder name, int len, int flags);
  public static string Run(string id, bool dock) {
    uint dn; int cr = CM_Locate_DevNodeW(out dn, id, 0);
    if (cr != 0) return "gone";
    if (dock) { uint p; cr = CM_Get_Parent(out p, dn, 0); if (cr != 0) return "err:" + cr; dn = p; }
    int veto; var sb = new StringBuilder(512);
    cr = dock ? CM_Request_Device_EjectW(dn, out veto, sb, sb.Capacity, 0) : CM_Query_And_Remove_SubTreeW(dn, out veto, sb, sb.Capacity, 1);
    return cr + ":" + veto;
  }
}
'@
$res = foreach ($n in @(__DISKS__)) {
  $id = (Get-CimInstance Win32_DiskDrive -Filter "Index=$n").PNPDeviceID
  if ($id) { [DWEject]::Run($id, __DOCK__) } else { 'gone' }
}
@($res) -join ','"#;

/// Ejects one dock bay (`dock` false) or the whole dock. `disks` are Windows disk numbers.
pub fn eject(env: &Env, disks: &[i64], dock: bool) -> Value {
    if env.demo {
        return ok(if dock { "Safe to unplug the dock (demo)" } else { "Drive ejected (demo)" });
    }
    if !cfg!(windows) {
        return fail("Eject is only implemented on Windows");
    }
    if disks.is_empty() {
        return fail("Windows did not report a disk number for this drive");
    }
    let list = disks.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(",");
    let ps = PS_EJECT.replace("__DISKS__", &list).replace("__DOCK__", if dock { "$true" } else { "$false" });
    let (_, out) = run("powershell.exe", &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &ps], 60);
    let results: Vec<&str> = out.trim().split(',').map(str::trim).filter(|x| !x.is_empty()).collect();
    if results.is_empty() {
        return fail("Windows did not answer the eject request");
    }
    // After the dock's USB device is ejected, the other bay's disk is already gone: that counts as success.
    for r in &results {
        if *r == "gone" || *r == "0:0" {
            continue;
        }
        let veto: i64 = r.split(':').nth(1).and_then(|v| v.parse().ok()).unwrap_or(-1);
        let why = match veto {
            3..=6 => "a program or Windows still has files open on it (a File Explorer window, a game, a copy in progress, or antivirus). Close it and try again",
            13 => "DockWatch needs to run as administrator to eject",
            10 => "the dock is not getting enough power",
            _ => "Windows refused the request",
        };
        return fail(format!("Could not eject: {why}."));
    }
    ok(if dock { "Safe to unplug the dock" } else { "Ejected. You can take the drive out of the bay" })
}

// ---------------- speed benchmark ----------------

const BENCH_CHUNK: usize = 4 << 20; // 4 MiB per request
const BENCH_TOTAL: usize = 512 << 20; // 512 MiB temp file

/// Sequential read/write speed through a temporary file on a mounted volume.
/// Never touches the raw device and never overwrites user data: it creates one file, reads it back, deletes it.
pub fn benchmark(env: &Env, letter: &str, free: f64, kind: &str) -> Value {
    if letter.len() != 1 || !letter.chars().all(|c| c.is_ascii_uppercase()) {
        return fail("This drive has no mounted volume");
    }
    if env.demo {
        std::thread::sleep(Duration::from_millis(2200));
        let (r, w) = match kind {
            "NVMe" => (3480.0, 3110.0),
            "SSD" => (418.0, 392.0),
            _ => (186.0, 179.0),
        };
        return bench_result(letter, r, w);
    }
    if free < (BENCH_TOTAL * 2) as f64 {
        return fail(format!("The speed test needs 1 GB free on {letter}:"));
    }
    let path = PathBuf::from(format!("{letter}:\\DockWatch-speedtest.tmp"));
    let res = bench_file(&path);
    let _ = std::fs::remove_file(&path);
    match res {
        Ok((r, w)) => bench_result(letter, r, w),
        Err(e) => fail(format!("Speed test failed on {letter}: ({e})")),
    }
}

fn bench_result(letter: &str, read: f64, write: f64) -> Value {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    json!({ "ok": true, "message": format!("Speed test done: read {read:.0} MB/s, write {write:.0} MB/s"),
            "read": read.round(), "write": write.round(), "letter": letter, "size": BENCH_TOTAL, "t": t })
}

/// Unbuffered + write-through so Windows' file cache can't inflate the numbers. Returns (read, write) in MB/s.
#[cfg(windows)]
fn bench_file(path: &Path) -> std::io::Result<(f64, f64)> {
    use std::io::Write;
    use std::os::windows::fs::OpenOptionsExt;
    const NO_BUFFERING: u32 = 0x2000_0000;
    const WRITE_THROUGH: u32 = 0x8000_0000;
    // Unbuffered I/O needs a sector-aligned buffer: over-allocate and start at a 4 KiB boundary.
    let mut raw = vec![0u8; BENCH_CHUNK + 4096];
    let off = raw.as_ptr().align_offset(4096);
    let buf = &mut raw[off..off + BENCH_CHUNK];
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15; // incompressible data, in case the bridge or SSD compresses
    for b in buf.chunks_mut(8) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        b.copy_from_slice(&x.to_le_bytes()[..b.len()]);
    }
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).custom_flags(NO_BUFFERING | WRITE_THROUGH).open(path)?;
    let t = Instant::now();
    for _ in 0..BENCH_TOTAL / BENCH_CHUNK {
        f.write_all(buf)?;
    }
    f.sync_all()?;
    let write = BENCH_TOTAL as f64 / t.elapsed().as_secs_f64() / 1e6;
    drop(f);
    let mut f = std::fs::OpenOptions::new().read(true).custom_flags(NO_BUFFERING).open(path)?;
    let t = Instant::now();
    let mut n = 0;
    while n < BENCH_TOTAL {
        let k = f.read(buf)?;
        if k == 0 {
            break;
        }
        n += k;
    }
    let read = n as f64 / t.elapsed().as_secs_f64() / 1e6;
    Ok((read, write))
}

#[cfg(not(windows))]
fn bench_file(_path: &Path) -> std::io::Result<(f64, f64)> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "Windows only"))
}

// ---------------- demo data ----------------

pub mod demo {
    use super::*;

    static TESTS: OnceLock<Mutex<HashMap<String, (Instant, u64)>>> = OnceLock::new();
    fn tests() -> &'static Mutex<HashMap<String, (Instant, u64)>> {
        TESTS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub fn drives() -> Vec<Value> {
        let mut v: Vec<Value> = serde_json::from_str(include_str!("../demo.json")).unwrap_or_default();
        let jitter = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) % 3) as i64 - 1;
        for d in v.iter_mut() {
            if let Some(t) = d["temp"].as_i64() {
                d["temp"] = json!(t + jitter);
            }
            d["health"] = assess(d);
        }
        v
    }

    pub fn start_test(id: &str, kind: &str) -> Value {
        let dur = if kind == "long" { 120 } else { 25 };
        tests().lock().unwrap().insert(id.into(), (Instant::now(), dur));
        ok(format!("{} self-test started (demo)", if kind == "long" { "Extended" } else { "Short" }))
    }

    pub fn test_status(id: &str) -> Value {
        let mut map = tests().lock().unwrap();
        let Some((start, dur)) = map.get(id).copied() else { return json!({ "running": false }) };
        let p = start.elapsed().as_secs_f64() / dur as f64;
        if p >= 1.0 {
            map.remove(id);
            return json!({ "running": false, "text": "completed without error" });
        }
        let remaining = (((1.0 - p) * 10.0).ceil() * 10.0).max(10.0) as i64;
        json!({ "running": true, "remaining": remaining, "text": "Self-test routine in progress" })
    }

    pub fn abort_test(id: &str) -> Value {
        tests().lock().unwrap().remove(id);
        ok("Self-test aborted (demo)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lun_from_disk_path() {
        let p = r"\\?\scsi#disk&ven_ssk&prod_#7&8a2dfd1&0&000001#{53f56307-b6bf-11d0-94f2-00a0c91efb8b}";
        assert_eq!(lun_of(p), Some(1));
        assert_eq!(lun_of(&p.replace("000001", "000000")), Some(0));
        assert_eq!(lun_of(""), None);
    }

    /// Writes and deletes a 512 MB temp file, so it only runs on request: cargo test --release -- --ignored
    /// Set DOCKWATCH_BENCH_DIR (e.g. E:\) to measure a dock drive instead of the temp folder.
    #[test]
    #[ignore]
    #[cfg(windows)]
    fn bench_temp_file() {
        let dir = std::env::var_os("DOCKWATCH_BENCH_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let path = dir.join("DockWatch-speedtest.tmp");
        let (r, w) = bench_file(&path).expect("benchmark");
        let _ = std::fs::remove_file(&path);
        println!("read {r:.0} MB/s, write {w:.0} MB/s");
        assert!(r > 1.0 && w > 1.0);
        assert!(!path.exists());
    }
}
