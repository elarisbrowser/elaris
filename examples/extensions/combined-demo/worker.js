// Exercises chrome.runtime, chrome.storage and extension network access in one worker, then reports a single JSON
// object. The browser process sees the report as a request for `/report?<json>`.
import { SERVER, UNGRANTED_SERVER } from './config.js';

const settle = async (work) => {
  try {
    return { ok: await work() };
  } catch (error) {
    return { error: String(error?.message ?? error) };
  }
};

const results = {};

results.runtime = {
  idMatchesUrl: chrome.runtime.getURL('x').startsWith(`chrome-extension://${chrome.runtime.id}/`),
  name: chrome.runtime.getManifest().name,
  version: chrome.runtime.getManifest().version,
};

const changes = [];
chrome.storage.onChanged.addListener((change, area) => changes.push({ area, keys: Object.keys(change) }));
await chrome.storage.local.set({ greeting: 'hello', counter: 1 });
await chrome.storage.session.set({ scratch: { n: 2 } });
results.storage = {
  local: await chrome.storage.local.get(['greeting', 'counter']),
  session: await chrome.storage.session.get('scratch'),
  bytes: await chrome.storage.local.getBytesInUse(null),
};
// Change events are delivered after the write resolves.
await new Promise((resolve) => setTimeout(resolve, 100));
results.storage.changes = changes;

results.network = {
  granted: await settle(async () => (await fetch(`${SERVER}/data`)).text()),
  ungranted: await settle(async () => (await fetch(`${UNGRANTED_SERVER}/data`)).text()),
};

await fetch(`/report?${encodeURIComponent(JSON.stringify(results))}`);
