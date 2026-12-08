// Demo data so the UI can be explored without drives (npm run demo).
const tests = {};

function attr(id, name, value, worst, thresh, raw, prefail = false) {
  return { id, name, value, worst, thresh, raw, rawStr: String(raw), prefail, failed: '' };
}

function base() {
  return [
    {
      id: '/dev/sdb|sat', device: '/dev/sdb', type: 'sat', protocol: 'ATA', bus: 'USB', isUsb: true, diskNumber: 1,
      model: 'WDC WD40EFRX-68N32N0', family: 'Western Digital Red', serial: 'WD-WCC7K4XXXXX1', firmware: '82.00A82',
      capacity: 4000787030016, rotation: 5400, kind: 'HDD', formFactor: '3.5 inches', sata: 'SATA 3.1', link: '6.0 Gb/s',
      smartPassed: true, smartEnabled: true, temp: 41, powerOnHours: 23874, powerCycles: 412,
      attrs: [
        attr(1, 'Raw Read Error Rate', 200, 200, 51, 0, true), attr(3, 'Spin Up Time', 172, 166, 21, 6366, true),
        attr(4, 'Start Stop Count', 100, 100, 0, 431), attr(5, 'Reallocated Sector Ct', 198, 198, 140, 8, true),
        attr(7, 'Seek Error Rate', 200, 200, 0, 0), attr(9, 'Power On Hours', 68, 68, 0, 23874),
        attr(10, 'Spin Retry Count', 100, 100, 0, 0), attr(12, 'Power Cycle Count', 100, 100, 0, 412),
        attr(193, 'Load Cycle Count', 196, 196, 0, 14211), attr(194, 'Temperature Celsius', 111, 100, 0, 41),
        attr(196, 'Reallocated Event Count', 199, 199, 0, 1), attr(197, 'Current Pending Sector', 200, 200, 0, 0),
        attr(198, 'Offline Uncorrectable', 100, 253, 0, 0), attr(199, 'UDMA CRC Error Count', 200, 200, 0, 0),
        attr(200, 'Multi Zone Error Rate', 200, 200, 0, 0),
      ],
      selfTest: { status: { value: 0, text: 'completed without error' }, polling: { short: 2, extended: 497 }, log: [
        { type: 'Short offline', result: 'Completed without error', passed: true, hours: 23801 },
        { type: 'Extended offline', result: 'Completed without error', passed: true, hours: 21944 },
      ] },
      volumes: [{ letter: 'E', label: 'Archive', fs: 'NTFS', size: 4000650883072, free: 1120182247424 }],
    },
    {
      id: '/dev/sdc|sat', device: '/dev/sdc', type: 'sat', protocol: 'ATA', bus: 'USB', isUsb: true, diskNumber: 2,
      model: 'Samsung SSD 870 EVO 1TB', family: 'Samsung based SSDs', serial: 'S6PUNX0TXXXXX2', firmware: 'SVT02B6Q',
      capacity: 1000204886016, rotation: 0, kind: 'SSD', formFactor: '2.5 inches', sata: 'SATA 3.3', link: '6.0 Gb/s',
      smartPassed: true, smartEnabled: true, temp: 34, powerOnHours: 6120, powerCycles: 988,
      attrs: [
        attr(5, 'Reallocated Sector Ct', 100, 100, 10, 0, true), attr(9, 'Power On Hours', 99, 99, 0, 6120),
        attr(12, 'Power Cycle Count', 99, 99, 0, 988), attr(177, 'Wear Leveling Count', 97, 97, 0, 31, true),
        attr(179, 'Used Rsvd Blk Cnt Tot', 100, 100, 10, 0, true), attr(181, 'Program Fail Cnt Total', 100, 100, 10, 0),
        attr(182, 'Erase Fail Count Total', 100, 100, 10, 0), attr(183, 'Runtime Bad Block', 100, 100, 10, 0, true),
        attr(187, 'Uncorrectable Error Cnt', 100, 100, 0, 0), attr(190, 'Airflow Temperature Cel', 66, 51, 0, 34),
        attr(195, 'ECC Error Rate', 200, 200, 0, 0), attr(199, 'CRC Error Count', 100, 100, 0, 0),
        attr(235, 'POR Recovery Count', 99, 99, 0, 61), attr(241, 'Total LBAs Written', 99, 99, 0, 38231187764),
      ],
      selfTest: { status: { value: 0, text: 'completed without error' }, polling: { short: 2, extended: 85 }, log: [] },
      volumes: [{ letter: 'F', label: 'Fast', fs: 'exFAT', size: 1000202240000, free: 612010852352 }],
    },
    {
      id: '/dev/nvme0|nvme', device: '/dev/nvme0', type: 'nvme', protocol: 'NVMe', bus: 'NVMe', isUsb: false, diskNumber: 0,
      model: 'WD_BLACK SN850X 2000GB', family: '', serial: '23XXXXXXXX03', firmware: '620361WD',
      capacity: 2000398934016, rotation: null, kind: 'NVMe', formFactor: 'M.2', sata: '', link: 'PCIe 4.0 x4',
      smartPassed: true, smartEnabled: true, temp: 47, powerOnHours: 3410, powerCycles: 702,
      attrs: [],
      nvme: { critical_warning: 0, temperature: 47, available_spare: 100, available_spare_threshold: 10, percentage_used: 2, data_units_read: 39182211, data_units_written: 30551210, media_errors: 0, num_err_log_entries: 0, unsafe_shutdowns: 31 },
      selfTest: { status: null, polling: null, log: [] },
      volumes: [{ letter: 'C', label: 'Windows', fs: 'NTFS', size: 2000397791232, free: 803181051904 }],
    },
  ];
}

function drives() {
  const { assessDemo } = module.exports;
  return base().map((d) => {
    d.realloc = (d.attrs.find((a) => a.id === 5) || {}).raw ?? null;
    d.pending = (d.attrs.find((a) => a.id === 197) || {}).raw ?? null;
    d.uncorrectable = (d.attrs.find((a) => a.id === 198) || {}).raw ?? null;
    d.crc = (d.attrs.find((a) => a.id === 199) || {}).raw ?? null;
    d.temp += Math.round(Math.random() * 2 - 1);
    d.asleep = false;
    d.health = assessDemo(d);
    return d;
  });
}

function startTest(id, kind) {
  tests[id] = { start: Date.now(), dur: kind === 'long' ? 120000 : 25000 };
  return { ok: true, message: `${kind === 'long' ? 'Extended' : 'Short'} self-test started (demo)` };
}
function testStatus(id) {
  const t = tests[id];
  if (!t) return { running: false };
  const p = (Date.now() - t.start) / t.dur;
  if (p >= 1) { delete tests[id]; return { running: false, text: 'completed without error' }; }
  return { running: true, remaining: Math.max(10, Math.ceil((1 - p) * 10) * 10), text: 'Self-test routine in progress' };
}
function abortTest(id) { delete tests[id]; return { ok: true, message: 'Self-test aborted (demo)' }; }
function signature() { return 'demo'; }

module.exports = { drives, startTest, testStatus, abortTest, signature, assessDemo: null };
