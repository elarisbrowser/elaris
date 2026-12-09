// A second extension's worker. It listens for messages, which only its own extension's contexts may send, and tries to
// reach the other extension by ID, which must fail: Elaris has no external messaging.
import './config.js';
import './report.js';
import { target } from './target.js';

const who = 'other';
report(who, 'worker-start', true);
chrome.runtime.onInstalled.addListener((details) => report(who, 'onInstalled', details));
chrome.runtime.onStartup.addListener(() => report(who, 'onStartup', true));
chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
  report(who, 'heard', { type: message?.type ?? null });
  sendResponse({ from: 'other' });
});
chrome.runtime.onConnect.addListener((port) => report(who, 'heard-connection', { name: port.name }));

setTimeout(() => {
  chrome.runtime.sendMessage(target, { type: 'from-other', value: 1 }, (response) => {
    report(who, 'to-other-extension', { response: response ?? null, lastError: chrome.runtime.lastError?.message ?? null });
  });
  const port = chrome.runtime.connect(target, { name: 'from-other' });
  port.onDisconnect.addListener(() => report(who, 'port-to-other-extension', { lastError: chrome.runtime.lastError?.message ?? null }));
}, 300);
