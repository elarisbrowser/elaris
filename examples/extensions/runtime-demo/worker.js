// The extension's module service worker. It answers the clients' messages, records who sent them, and reports its own
// lifecycle events. Every start of the worker reports `worker-start`, so a restart is visible to the harness.
import './config.js';
import './report.js';
import './battery.js';

const who = 'worker';
report(who, 'worker-start', { time: Date.now() });

chrome.runtime.onInstalled.addListener((details) => report(who, 'onInstalled', details));
chrome.runtime.onStartup.addListener(() => report(who, 'onStartup', true));

// Several listeners, to see which answer a client gets and that all of them run.
chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
  if (message?.type === 'multi') report(who, 'multi-first-listener-ran', true);
});
chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
  switch (message?.type) {
    case 'echo':
      sendResponse({ echo: message.value });
      return;
    case 'async':
      setTimeout(() => sendResponse({ late: true }), 100);
      return true;
    case 'multi':
      sendResponse({ from: 'second-listener' });
      return;
    case 'twice':
      sendResponse({ n: 1 });
      sendResponse({ n: 2 });
      return;
    case 'throws':
      throw new Error('listener failed');
    case 'undefined':
      sendResponse();
      return;
    case 'returns-promise':
      return Promise.resolve({ promised: true });
    case 'sender':
      sendResponse({ keys: Object.keys(sender).sort(), id: sender.id === chrome.runtime.id, origin: sender.origin, url: sender.url, frameId: sender.frameId, documentIdLength: sender.documentId?.length, documentLifecycle: sender.documentLifecycle, hasTab: 'tab' in sender });
      return;
    default:
      return;
  }
});
chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
  if (message?.type === 'multi') sendResponse({ from: 'third-listener' });
});

// Nothing from another extension may arrive here.
chrome.runtime.onMessage.addListener((message) => {
  if (message?.type === 'from-other') report(who, 'heard-another-extension', true);
});

chrome.runtime.onConnect.addListener((port) => {
  report(who, 'onConnect', { name: port.name, senderKeys: Object.keys(port.sender ?? {}).sort(), senderId: port.sender?.id === chrome.runtime.id });
  port.onMessage.addListener((message) => {
    if (message.stage === 'hello') port.postMessage({ stage: 'echo', got: message });
    if (message.stage === 'bye') {
      report(who, 'port-bye', true);
      port.disconnect();
    }
  });
  port.onDisconnect.addListener(() => report(who, 'worker-port-disconnected', { name: port.name }));
});

// With nothing else open yet, nothing can take a message the worker sends.
setTimeout(async () => {
  await runShape(who);
  report(who, 'send-with-no-other-context', await new Promise((resolve) => {
    chrome.runtime.sendMessage({ type: 'nobody-home' }, (response) => resolve({ response, lastError: chrome.runtime.lastError?.message ?? null }));
  }));
}, 0);

// In Chromium the worker opens its own page so the run needs no driver; Elaris has no tabs API, so its harness does.
if (typeof chrome.tabs?.create === 'function') {
  setTimeout(() => chrome.tabs.create({ url: chrome.runtime.getURL('page.html') }), 1500);
}
