// Records what the worker sees and opens extension pages by their real and dynamic URLs.
const send = (obj) => fetch('http://127.0.0.1:__PORT__/report', { method: 'POST', body: JSON.stringify(obj) });
(async () => {
  const { starts = 0 } = await chrome.storage.local.get('starts');
  await chrome.storage.local.set({ starts: starts + 1, k: 'persisted' });
  const dyn = chrome.runtime.getURL('dyn.js');
  await send({ ['worker' + (starts + 1)]: { id: chrome.runtime.id, dynamicHost: new URL(dyn).host, dyn, stat: chrome.runtime.getURL('static.js'), priv: chrome.runtime.getURL('private.js'), starts: starts + 1 } });
  if (starts === 0) {
    const host = new URL(dyn).host;
    for (const [label, h] of [['viaRealId', chrome.runtime.id], ['viaDynamicHost', host]]) {
      const tab = await chrome.tabs.create({ url: `chrome-extension://${h}/dyn.html?label=${label}`, active: false }).catch((e) => send({ ['create:' + label]: String(e) }));
      // Where the tab ended up, in case the page never ran.
      setTimeout(async () => send({ ['tab:' + label]: await chrome.tabs.get(tab.id).then((t) => ({ url: t.url, pendingUrl: t.pendingUrl, title: t.title, status: t.status }), (e) => String(e)) }), 3000);
    }
  }
})();
