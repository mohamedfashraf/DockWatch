// smartctl wrapper: discovery, parsing, health scoring and drive actions.
const { execFile } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const demo = require('./demo');

const IS_WIN = process.platform === 'win32';
const DEMO = process.env.DOCKWATCH_DEMO === '1' || process.argv.includes('--demo');

let ENV = null;

const toArr = (x) => (x == null ? [] : Array.isArray(x) ? x : [x]);

function run(file, args, timeout = 90000) {
  return new Promise((resolve) => {
    execFile(file, args, { windowsHide: true, maxBuffer: 32 * 1024 * 1024, timeout }, (err, stdout, stderr) => {
      resolve({ code: err ? (typeof err.code === 'number' ? err.code : -1) : 0, stdout: stdout || '', stderr: stderr || '', err });
    });
  });
}

function parseJson(text) {
  try { return JSON.parse(text); } catch { return null; }
}

async function findSmartctl() {
  const exe = IS_WIN ? 'smartctl.exe' : 'smartctl';
  const candidates = [];
  if (process.resourcesPath) candidates.push(path.join(process.resourcesPath, 'smartctl', exe));
  candidates.push(path.join(__dirname, '..', 'vendor', 'smartctl', exe));
  if (IS_WIN) {
    for (const base of [process.env.ProgramW6432, process.env.ProgramFiles, process.env['ProgramFiles(x86)'], 'C:\\Program Files']) {
      if (base) candidates.push(path.join(base, 'smartmontools', 'bin', exe));
    }
    candidates.push(path.join(os.homedir(), 'scoop', 'apps', 'smartmontools', 'current', 'bin', exe));
    candidates.push('C:\\ProgramData\\chocolatey\\bin\\smartctl.exe');
  } else {
    candidates.push('/usr/sbin/smartctl', '/usr/local/sbin/smartctl', '/opt/homebrew/sbin/smartctl', '/opt/homebrew/bin/smartctl', '/usr/local/bin/smartctl');
  }
  for (const c of candidates) {
    try { if (fs.existsSync(c)) return c; } catch { /* ignore */ }
  }
  const r = await run(IS_WIN ? 'where' : 'which', ['smartctl'], 10000);
  if (r.code === 0) {
    const first = r.stdout.split(/\r?\n/).map((s) => s.trim()).find(Boolean);
    if (first) return first;
  }
  return null;
}

async function isAdmin() {
  if (IS_WIN) return (await run('net', ['session'], 10000)).code === 0;
  return typeof process.getuid === 'function' && process.getuid() === 0;
}

async function environment(force = false) {
  if (ENV && !force) return ENV;
  if (DEMO) {
    ENV = { demo: true, smartctl: 'demo', version: '7.4 (demo)', admin: true, platform: process.platform };
    return ENV;
  }
  const smartctl = await findSmartctl();
  let version = null;
  if (smartctl) {
    const v = parseJson((await run(smartctl, ['-j', '--version'], 15000)).stdout);
    version = v && v.smartctl && v.smartctl.version ? v.smartctl.version.join('.') : null;
  }
  ENV = { demo: false, smartctl, version, admin: await isAdmin(), platform: process.platform };
  return ENV;
}

async function smartJson(args, timeout) {
  const env = await environment();
  if (!env.smartctl) throw new Error('smartctl-missing');
  const r = await run(env.smartctl, [...args, '-j'], timeout);
  return { json: parseJson(r.stdout), code: r.code, raw: r };
}

// ---------- Windows disk / volume mapping ----------
const PS_DISKS = [
  "$ErrorActionPreference='SilentlyContinue'",
  '$disks = @(Get-Disk | ForEach-Object { [pscustomobject]@{ n=[int]$_.Number; name="$($_.FriendlyName)"; bus="$($_.BusType)"; serial=("$($_.SerialNumber)").Trim(); size=[double]$_.Size } })',
  '$parts = @(Get-Partition | Where-Object { $_.DriveLetter } | ForEach-Object { [pscustomobject]@{ n=[int]$_.DiskNumber; l="$($_.DriveLetter)" } })',
  '$vols = @(Get-Volume | Where-Object { $_.DriveLetter } | ForEach-Object { [pscustomobject]@{ l="$($_.DriveLetter)"; label="$($_.FileSystemLabel)"; fs="$($_.FileSystem)"; size=[double]$_.Size; free=[double]$_.SizeRemaining } })',
  '[pscustomobject]@{ disks=$disks; parts=$parts; vols=$vols } | ConvertTo-Json -Depth 5 -Compress',
].join('\n');

const BUS_NAMES = { 0: 'Unknown', 1: 'SCSI', 2: 'ATAPI', 3: 'ATA', 4: '1394', 5: 'SSA', 6: 'Fibre', 7: 'USB', 8: 'RAID', 9: 'iSCSI', 10: 'SAS', 11: 'SATA', 12: 'SD', 13: 'MMC', 14: 'Virtual', 15: 'VHD', 16: 'Spaces', 17: 'NVMe' };

async function windowsDisks() {
  const r = await run('powershell.exe', ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-Command', PS_DISKS], 30000);
  const j = parseJson(r.stdout);
  if (!j) return [];
  const vols = toArr(j.vols);
  const parts = toArr(j.parts);
  return toArr(j.disks).map((d) => {
    const bus = /^\d+$/.test(String(d.bus)) ? BUS_NAMES[d.bus] || String(d.bus) : String(d.bus || 'Unknown');
    const letters = parts.filter((p) => p.n === d.n).map((p) => String(p.l).toUpperCase());
    return {
      n: d.n, name: d.name, bus, serial: d.serial, size: d.size,
      volumes: letters.map((l) => {
        const v = vols.find((x) => String(x.l).toUpperCase() === l) || {};
        return { letter: l, label: v.label || '', fs: v.fs || '', size: v.size || 0, free: v.free || 0 };
      }),
    };
  });
}

function diskIndexFromName(name) {
  let m = /^\/dev\/sd([a-z]+)$/i.exec(name);
  if (m) {
    let n = 0;
    for (const ch of m[1].toLowerCase()) n = n * 26 + (ch.charCodeAt(0) - 96);
    return n - 1;
  }
  m = /^\/dev\/pd(\d+)$/i.exec(name);
  return m ? Number(m[1]) : null;
}

// ---------- parsing ----------
function attrRaw(attrs, ids) {
  for (const id of toArr(ids)) {
    const a = attrs.find((x) => x.id === id);
    if (a && typeof a.raw === 'number') return a.raw;
  }
  return null;
}

function normalize(j, name, type) {
  const isNvme = (j.device && j.device.protocol === 'NVMe') || !!j.nvme_smart_health_information_log;
  const attrs = toArr(j.ata_smart_attributes && j.ata_smart_attributes.table).map((a) => ({
    id: a.id, name: (a.name || '').replace(/_/g, ' '), value: a.value, worst: a.worst, thresh: a.thresh,
    raw: a.raw ? a.raw.value : null, rawStr: a.raw ? a.raw.string : '', prefail: !!(a.flags && a.flags.prefailure),
    failed: a.when_failed || '',
  }));
  const st = j.ata_smart_data && j.ata_smart_data.self_test;
  const ataLog = toArr(j.ata_smart_self_test_log && j.ata_smart_self_test_log.standard && j.ata_smart_self_test_log.standard.table);
  const nvmeLog = toArr(j.nvme_self_test_log && j.nvme_self_test_log.table);
  const log = ataLog.length
    ? ataLog.map((e) => ({ type: e.type && e.type.string, result: e.status && e.status.string, passed: e.status ? e.status.passed !== false : true, hours: e.lifetime_hours }))
    : nvmeLog.map((e) => ({ type: e.self_test_code && e.self_test_code.string, result: e.self_test_result && e.self_test_result.string, passed: !(e.self_test_result && e.self_test_result.value), hours: e.power_on_hours }));
  const nv = j.nvme_smart_health_information_log || null;

  const d = {
    id: `${name}|${type}`,
    device: name,
    type,
    protocol: (j.device && j.device.protocol) || (isNvme ? 'NVMe' : 'ATA'),
    model: j.model_name || j.model_family || 'Unknown drive',
    family: j.model_family || '',
    serial: j.serial_number || '',
    firmware: j.firmware_version || '',
    capacity: (j.user_capacity && j.user_capacity.bytes) || j.nvme_total_capacity || 0,
    rotation: j.rotation_rate,
    kind: isNvme ? 'NVMe' : j.rotation_rate === 0 ? 'SSD' : j.rotation_rate ? 'HDD' : 'Drive',
    formFactor: (j.form_factor && j.form_factor.name) || '',
    sata: (j.sata_version && j.sata_version.string) || '',
    link: (j.interface_speed && j.interface_speed.current && j.interface_speed.current.string) || '',
    smartPassed: j.smart_status ? j.smart_status.passed : null,
    smartEnabled: j.smart_support ? j.smart_support.enabled : null,
    temp: j.temperature ? j.temperature.current : nv ? nv.temperature : null,
    powerOnHours: j.power_on_time ? j.power_on_time.hours : nv ? nv.power_on_hours : null,
    powerCycles: j.power_cycle_count != null ? j.power_cycle_count : nv ? nv.power_cycles : null,
    attrs,
    nvme: nv,
    selfTest: {
      status: st && st.status ? { value: st.status.value, text: st.status.string, remaining: st.status.remaining_percent } : null,
      polling: st && st.polling_minutes ? st.polling_minutes : null,
      log: log.slice(0, 21),
    },
    asleep: false,
  };
  d.realloc = attrRaw(attrs, 5);
  d.pending = attrRaw(attrs, 197);
  d.uncorrectable = attrRaw(attrs, [198, 187]);
  d.crc = attrRaw(attrs, 199);
  d.health = assess(d);
  return d;
}

function assess(d) {
  let score = 100;
  const issues = [];
  const hit = (pts, msg) => { score -= pts; issues.push(msg); };

  if (d.smartPassed === false) { score = Math.min(score, 5); issues.push('SMART overall self-assessment FAILED — back up now'); }
  const failing = d.attrs.filter((a) => a.failed === 'now');
  if (failing.length) { score = Math.min(score, 15); issues.push(`Failing attribute: ${failing.map((a) => a.name).join(', ')}`); }

  if (d.realloc > 0) hit(d.realloc > 200 ? 45 : d.realloc > 50 ? 30 : 15, `${d.realloc} reallocated sector${d.realloc === 1 ? '' : 's'}`);
  if (d.pending > 0) hit(d.pending > 20 ? 40 : 25, `${d.pending} pending (unstable) sector${d.pending === 1 ? '' : 's'}`);
  if (d.uncorrectable > 0) hit(20, `${d.uncorrectable} uncorrectable error${d.uncorrectable === 1 ? '' : 's'}`);
  if (d.crc > 0) hit(3, `${d.crc} CRC errors (usually cable / dock connection, not the disk)`);

  // SSD wear
  const lifeAttr = d.attrs.find((a) => [231, 233, 202, 177, 169].includes(a.id));
  if (d.kind === 'SSD' && lifeAttr && typeof lifeAttr.value === 'number' && lifeAttr.value <= 100) {
    if (lifeAttr.value < 50) hit(Math.round((50 - lifeAttr.value) / 2) + 10, `SSD life remaining ~${lifeAttr.value}%`);
  }
  if (d.nvme) {
    if (d.nvme.critical_warning) { score = Math.min(score, 20); issues.push('NVMe critical warning flag set'); }
    if (d.nvme.percentage_used > 50) hit(Math.round((d.nvme.percentage_used - 50) / 2) + 5, `${d.nvme.percentage_used}% of rated endurance used`);
    if (d.nvme.media_errors > 0) hit(20, `${d.nvme.media_errors} media errors`);
    if (d.nvme.available_spare != null && d.nvme.available_spare_threshold != null && d.nvme.available_spare <= d.nvme.available_spare_threshold) { score = Math.min(score, 20); issues.push('Available spare below threshold'); }
  }

  if (d.temp >= 60) hit(10, `Running hot (${d.temp}°C)`);
  else if (d.temp >= 55) hit(5, `Warm (${d.temp}°C)`);

  if (d.selfTest.log[0] && d.selfTest.log[0].passed === false) hit(20, `Last self-test: ${d.selfTest.log[0].result}`);

  score = Math.max(0, Math.min(100, Math.round(score)));
  const level = score >= 85 ? 'good' : score >= 60 ? 'warn' : 'bad';
  return { score, level, issues, label: level === 'good' ? 'Healthy' : level === 'warn' ? 'Needs attention' : 'At risk' };
}

function looksAsleep(j, r) {
  const txt = `${r.stdout}\n${r.stderr}`;
  const msgs = toArr(j && j.smartctl && j.smartctl.messages).map((m) => m.string).join(' ');
  return /STANDBY|SLEEP/i.test(msgs + txt) && !(j && j.model_name);
}

async function readDrive(name, type, noWake) {
  const args = ['-a', '-d', type, name];
  if (noWake) args.unshift('-n', 'standby');
  const env = await environment();
  const r = await run(env.smartctl, [...args, '-j'], 90000);
  const j = parseJson(r.stdout);
  if (looksAsleep(j, r)) return { asleep: true };
  if (!j || !(j.model_name || j.serial_number || j.model_family)) return null;
  const hasData = j.ata_smart_attributes || j.nvme_smart_health_information_log || j.smart_status;
  return hasData ? normalize(j, name, type) : { partial: normalize(j, name, type) };
}

const validName = (n) => /^\/dev\/[a-z0-9]+$/i.test(n);
const validType = (t) => /^[a-z0-9,]+$/i.test(t);

async function collect({ noWake = false } = {}) {
  if (DEMO) return demo.drives();
  const scan = await smartJson(['--scan-open'], 60000);
  const devs = toArr(scan.json && scan.json.devices).filter((d) => validName(d.name));
  const winDisks = IS_WIN ? await windowsDisks() : [];
  const out = [];
  const serials = new Set();

  for (const dev of devs) {
    const primary = validType(dev.type || '') ? dev.type : 'auto';
    const tries = [primary];
    if (dev.protocol !== 'NVMe') for (const t of ['sat', 'usbjmicron,0', 'usbjmicron,1', 'usbasm1352r,0', 'usbasm1352r,1']) if (!tries.includes(t)) tries.push(t);

    let got = 0;
    let partial = null;
    let multiPort = null; // bridge prefix whose port 0 worked -> also probe port 1
    for (const t of tries) {
      const port1 = /,1$/.test(t);
      if (got && !(port1 && multiPort && t.startsWith(multiPort))) continue;
      if (!got && port1) continue;
      const res = await readDrive(dev.name, t, noWake);
      if (!res) continue;
      if (res.asleep) { out.push({ id: `${dev.name}|${t}`, device: dev.name, type: t, asleep: true }); got++; break; }
      if (res.partial) { partial = partial || res.partial; continue; }
      if (res.serial && serials.has(res.serial)) { if (got) continue; got++; break; }
      if (res.serial) serials.add(res.serial);
      out.push(res);
      got++;
      const m = /^(usbjmicron|usbasm1352r),0$/.exec(t);
      if (m) multiPort = m[1]; else break;
    }
    if (!got && partial && !(partial.serial && serials.has(partial.serial))) {
      partial.health = { score: null, level: 'unknown', issues: ['Dock did not pass SMART data through'], label: 'No SMART data' };
      out.push(partial);
    }
  }

  for (const d of out) {
    if (!IS_WIN) continue;
    const idx = diskIndexFromName(d.device);
    let wd = winDisks.find((w) => w.n === idx);
    if (d.serial) wd = winDisks.find((w) => w.serial && (w.serial === d.serial || w.serial.includes(d.serial))) || wd;
    if (wd) { d.bus = wd.bus; d.diskNumber = wd.n; d.volumes = wd.volumes; }
  }
  for (const d of out) {
    d.volumes = d.volumes || [];
    d.isUsb = d.bus ? d.bus === 'USB' : /usb|sat/i.test(d.type || '');
  }
  out.sort((a, b) => (b.isUsb - a.isUsb) || String(a.device).localeCompare(String(b.device)));
  return out;
}

async function quickScanSignature() {
  if (DEMO) return demo.signature();
  const env = await environment();
  if (!env.smartctl) return '';
  const r = await smartJson(['--scan'], 20000);
  return toArr(r.json && r.json.devices).map((d) => `${d.name}:${d.type}`).sort().join(',');
}

function splitId(id) {
  const i = String(id).indexOf('|');
  const name = id.slice(0, i);
  const type = id.slice(i + 1);
  if (!validName(name) || !validType(type)) throw new Error('Invalid drive id');
  return { name, type };
}

async function startSelfTest(id, kind) {
  if (DEMO) return demo.startTest(id, kind);
  const { name, type } = splitId(id);
  const k = kind === 'long' ? 'long' : 'short';
  const { json } = await smartJson(['-t', k, '-d', type, name]);
  const msgs = toArr(json && json.smartctl && json.smartctl.messages).map((m) => m.string).join(' ');
  const ok = !!json && !(json.smartctl && json.smartctl.exit_status & 0b11);
  return { ok, message: ok ? `${k === 'long' ? 'Extended' : 'Short'} self-test started` : msgs || 'Drive refused the self-test command' };
}

async function selfTestStatus(id) {
  if (DEMO) return demo.testStatus(id);
  const { name, type } = splitId(id);
  const { json } = await smartJson(['-c', '-l', 'selftest', '-d', type, name]);
  if (!json) return { running: false };
  const st = json.ata_smart_data && json.ata_smart_data.self_test && json.ata_smart_data.self_test.status;
  if (st) {
    const running = (st.value >> 4) === 15;
    return { running, remaining: running ? st.remaining_percent : 0, text: st.string };
  }
  const nl = json.nvme_self_test_log;
  if (nl && nl.current_self_test_operation) {
    const running = nl.current_self_test_operation.value !== 0;
    return { running, remaining: running ? 100 - (nl.current_self_test_completion_percent || 0) : 0, text: nl.current_self_test_operation.string };
  }
  return { running: false };
}

async function abortSelfTest(id) {
  if (DEMO) return demo.abortTest(id);
  const { name, type } = splitId(id);
  await smartJson(['-X', '-d', type, name]);
  return { ok: true, message: 'Self-test aborted' };
}

async function standby(id) {
  if (DEMO) return { ok: true, message: 'Drive spun down (demo)' };
  const { name, type } = splitId(id);
  const env = await environment();
  const r = await run(env.smartctl, ['-s', 'standby,now', '-d', type, name], 30000);
  const ok = !(r.code & 0b11);
  return { ok, message: ok ? 'Drive spun down — it wakes automatically when accessed' : 'This drive / dock refused the standby command' };
}

async function eject(letters) {
  const valid = toArr(letters).filter((l) => /^[A-Z]$/.test(l));
  if (DEMO) return { ok: true, message: `Ejected ${valid.join(', ')}: (demo)` };
  if (!IS_WIN) return { ok: false, message: 'Eject is only implemented on Windows' };
  if (!valid.length) return { ok: false, message: 'This drive has no mounted volumes' };
  const ps = `$s = New-Object -ComObject Shell.Application; foreach ($l in @(${valid.map((l) => `'${l}'`).join(',')})) { $i = $s.Namespace(17).ParseName("$($l):"); if ($i) { $i.InvokeVerb('Eject') } }`;
  await run('powershell.exe', ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-Command', ps], 30000);
  return { ok: true, message: `Ejected ${valid.map((l) => l + ':').join(', ')} — safe to power off the dock once the light stops blinking` };
}

demo.assessDemo = assess;

// Speed test. Real measurements need unbuffered, sector-aligned I/O, which Node can't do reliably,
// so outside demo mode this lives in the Rust build only (src-tauri/src/smart.rs: benchmark).
async function benchmark(letter, free, kind) {
  if (!/^[A-Z]$/.test(letter || '')) return { ok: false, message: 'This drive has no mounted volume' };
  if (!DEMO) return { ok: false, message: 'The speed test is available in the Tauri build (npm run tauri:dev)' };
  await new Promise((r) => setTimeout(r, 2200));
  const [read, write] = kind === 'NVMe' ? [3480, 3110] : kind === 'SSD' ? [418, 392] : [186, 179];
  return { ok: true, message: `Speed test done: read ${read} MB/s, write ${write} MB/s`, read, write, letter, size: 512 * 1048576, t: Date.now() };
}

module.exports = { environment, collect, quickScanSignature, startSelfTest, selfTestStatus, abortSelfTest, standby, eject, benchmark, run, DEMO, IS_WIN };
