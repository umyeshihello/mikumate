const { contextBridge, ipcRenderer } = require('electron');

contextBridge.exposeInMainWorld('mate', {
  on: (ch, fn) => {
    if (['init', 'cursor', 'cmd', 'cfg', 'load-model', 'voices'].includes(ch)) ipcRenderer.on(ch, (_e, d) => fn(d));
  },
  hit: (over) => ipcRenderer.send('hit', over),
  menu: () => ipcRenderer.send('menu'),
  chooseModel: () => ipcRenderer.send('choose-model'),
  readFile: (which) => ipcRenderer.invoke('read-file', which),
  voices: () => ipcRenderer.invoke('voices'),
  snap: (name) => ipcRenderer.invoke('snap', name),
  testDone: () => ipcRenderer.send('test-done'),
  log: (m) => ipcRenderer.send('log', String(m)),
});
