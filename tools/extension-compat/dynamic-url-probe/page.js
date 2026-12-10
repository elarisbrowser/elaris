// Runs in an extension page; reports what the page is.
(async () => {
  const text = (value) => (value === undefined ? 'undefined' : String(value));
  const ownFetch = async (url) => { try { return (await fetch(url)).status; } catch (e) { return 'error'; } };
  const report = {
    href: location.href, origin: location.origin, id: chrome.runtime.id,
    getURLDyn: chrome.runtime.getURL('dyn.js'), getURLStatic: chrome.runtime.getURL('static.js'), getURLPrivate: chrome.runtime.getURL('private.js'),
    fetchOwnPrivate: await ownFetch('private.js'), fetchOwnDyn: await ownFetch('dyn.js'),
    staticIdFetchDyn: await ownFetch(`chrome-extension://${chrome.runtime.id}/dyn.js`),
    storageKey: await new Promise((r) => chrome.storage.local.get('k', (v) => r(JSON.stringify(v)))).catch(() => 'n/a'),
  };
  const label = new URLSearchParams(location.search).get('label') || 'page';
  await fetch('http://127.0.0.1:__PORT__/report', { method: 'POST', body: JSON.stringify({ ['page:' + label]: report }) });
})();
