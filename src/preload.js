'use strict';
const { contextBridge, ipcRenderer } = require('electron');

contextBridge.exposeInMainWorld('marstek', {
  init: () => ipcRenderer.invoke('init'),
  saveSettings: (s) => ipcRenderer.invoke('save-settings', s),
  setLang: (lang) => ipcRenderer.invoke('set-lang', lang),
  retry: () => ipcRenderer.invoke('retry'),
  discover: () => ipcRenderer.invoke('discover'),
  openLog: () => ipcRenderer.invoke('open-log'),
  onState: (fn) => ipcRenderer.on('state', (_e, s) => fn(s)),
  onLog: (fn) => ipcRenderer.on('log', (_e, l) => fn(l)),
});
