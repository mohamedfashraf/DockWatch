// Bridges the UI to the Tauri (Rust) backend.
(function () {
  if (window.api || !window.__TAURI__) return;
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;

  window.api = {
    platform: /Windows/.test(navigator.userAgent) ? 'win32' : /Mac/.test(navigator.userAgent) ? 'darwin' : 'linux',
    getState: () => invoke('state_get'),
    refresh: () => invoke('scan_now'),
    selfTest: (id, kind) => invoke('drive_selftest', { id, kind }),
    testStatus: (id) => invoke('drive_teststatus', { id }),
    abortTest: (id) => invoke('drive_aborttest', { id }),
    standby: (id) => invoke('drive_standby', { id }),
    wake: (id) => invoke('drive_wake', { id }),
    eject: (id) => invoke('drive_eject', { id }),
    ejectDock: () => invoke('dock_eject'),
    openVolume: (letter) => invoke('drive_open', { letter }),
    benchmark: (id) => invoke('drive_bench', { id }),
    saveFile: (name, content) => invoke('app_save_file', { name, content }),
    history: (serial) => invoke('history_get', { serial }),
    getSettings: () => invoke('settings_get'),
    setSettings: (patch) => invoke('settings_set', { patch }),
    relaunchAdmin: () => invoke('app_relaunch_admin'),
    installSmartctl: () => invoke('app_install_smartctl'),
    recheck: () => invoke('app_recheck'),
    openUrl: (url) => invoke('app_open_url', { url }),
    checkUpdate: () => invoke('update_check'),
    installUpdate: () => invoke('update_install'),
    onState: (cb) => {
      let un = null;
      listen('state', (e) => cb(e.payload)).then((u) => { un = u; });
      return () => un && un();
    },
  };

  // Frameless window: custom controls + drag region.
  document.body.classList.add('tauri');
  const bar = document.querySelector('.tb-actions');
  [['win_minimize', 'Minimize', ICONS.minimize],
   ['win_toggle_max', 'Maximize', ICONS.maximize],
   ['win_close', 'Close', ICONS.close]].forEach(([cmd, title, svg]) => {
    const b = document.createElement('button');
    b.className = `icon-btn win-ctl${cmd === 'win_close' ? ' close' : ''}`;
    b.title = title;
    b.setAttribute('aria-label', title);
    b.innerHTML = svg;
    b.addEventListener('click', () => invoke(cmd));
    bar.appendChild(b);
  });
  const titlebar = document.querySelector('.titlebar');
  titlebar.addEventListener('mousedown', (e) => {
    if (e.button !== 0 || e.target.closest('button, .pill')) return;
    if (e.detail === 2) invoke('win_toggle_max'); else invoke('win_drag');
  });
})();
