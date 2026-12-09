const { contextBridge, ipcRenderer } = require('electron');

const inv = (channel, ...args) => ipcRenderer.invoke(channel, ...args);

contextBridge.exposeInMainWorld('api', {
  platform: process.platform,
  getState: () => inv('state:get'),
  refresh: () => inv('scan:now'),
  selfTest: (id, kind) => inv('drive:selftest', id, kind),
  testStatus: (id) => inv('drive:teststatus', id),
  abortTest: (id) => inv('drive:aborttest', id),
  standby: (id) => inv('drive:standby', id),
  eject: (id) => inv('drive:eject', id),
  openVolume: (letter) => inv('drive:open', letter),
  benchmark: (id) => inv('drive:bench', id),
  saveFile: (name, content) => inv('app:saveFile', name, content),
  history: (serial) => inv('history:get', serial),
  getSettings: () => inv('settings:get'),
  setSettings: (patch) => inv('settings:set', patch),
  relaunchAdmin: () => inv('app:relaunchAdmin'),
  installSmartctl: () => inv('app:installSmartctl'),
  recheck: () => inv('app:recheck'),
  openUrl: (url) => inv('app:openUrl', url),
  onState: (cb) => {
    const handler = (_e, s) => cb(s);
    ipcRenderer.on('state', handler);
    return () => ipcRenderer.removeListener('state', handler);
  },
});
