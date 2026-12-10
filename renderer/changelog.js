// Release notes, newest first. The app shows them in Settings > Updates, and the release workflow
// copies the entry for the tagged version into latest.json and the GitHub release.
// Add an entry here before tagging a release.
const CHANGELOG = [
  { v: '1.7.0', date: '2026-12-10', items: [
    'Right-click a drive card or row for its actions: details, open, spin down or wake, quick self-test, eject, rename, mute, export',
    'A drive you spin down stays down: the SSK dock always reports its drives as awake, so DockWatch now sends a spun-down drive nothing until you wake it',
    'If Windows or a program wakes a spun-down drive, its panel says so and when',
  ] },
  { v: '1.6.0', date: '2026-12-09', items: [
    'Eject and Safe to unplug use Windows safe removal, and say what is blocking them when Windows refuses',
    'A drive you spin down stays asleep: background checks no longer wake it',
    'Attributes tab explains the values that matter in plain words; the full technical table folds away',
    'Release notes are a compact list: one line per version, click to expand',
    'The Settings sidebar no longer shifts when you switch sections',
  ] },
  { v: '1.5.1', date: '2026-12-09', items: [
    'The SMART tab is now called Attributes, without the count badge',
    '"Show older versions" folds away again when you leave Updates or close Settings',
  ] },
  { v: '1.5.0', date: '2026-12-09', items: [
    'Health trends: DockWatch tells you when bad sectors, pending sectors or connection errors grow, even if it happened while the app was closed',
    'Safe to unplug: one button flushes and ejects every drive in the dock so you can switch it off',
    'Name your drives (⋯ > Rename drive); the names show everywhere, including the tray and notifications',
    'Best use: each drive says whether it suits games, files and backups, or only backup copies, and why',
    'Dark theme is now a soft grey that is easier on the eyes; pure black is still there as the Black theme',
  ] },
  { v: '1.4.0', date: '2026-12-09', items: [
    'Cards show which bay of the SSK dock each drive is in, and an empty bay shows as empty',
    'Only the drives in the dock are shown; the laptop\'s own drives are left out',
    'Release notes are shown inside the app, in Settings > Updates',
    'The version is shown in the title bar; click it to see what\'s new',
    'Hottest drive names the drive and its bay',
    '"Last scan" counts up live',
  ] },
  { v: '1.3.2', date: '2026-12-09', items: [
    'Drive panel reorganized: key numbers at the top, one row of actions, rarer actions in the ⋯ menu',
    'Settings split into sections with a sidebar',
    'Unmute drives one at a time',
  ] },
  { v: '1.3.1', date: '2026-12-09', items: [
    'Running tests and speed tests show in the title bar, even after closing the drive panel',
    'Tooltips match the app\'s look',
    'Self-tests are followed in the background, with a notification when they finish',
    'Calmer motion: quiet fades only',
  ] },
  { v: '1.3.0', date: '2026-12-09', items: [
    'Cards show progress while a drive spins down or wakes up',
    'Cleaner tray tooltip with drive letters and temperatures',
    'Green live dot on the Monitoring pill',
  ] },
  { v: '1.2.0', date: '2026-12-09', items: [
    'Updates install from inside the app',
    'Settings became a full page',
    'Clearer health labels',
  ] },
  { v: '1.1.1', date: '2026-12-09', items: ['Smaller and lighter: the old Electron build is gone'] },
  { v: '1.1.0', date: '2026-12-09', items: [
    'Speed test per bay',
    'Export a drive\'s data to CSV',
    'Mute alerts for one drive',
    'Temperature history for 24 hours, 7 days or 30 days',
  ] },
  { v: '1.0.0', date: '2026-12-09', items: ['First release'] },
];
if (typeof module !== 'undefined') module.exports = CHANGELOG;
