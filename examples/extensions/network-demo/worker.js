importScripts('target.js');

// The tests watch the worker through requests it makes to `/report`, which the browser process sees.
const report = (key, value) => fetch(`/report?${key}=${encodeURIComponent(value)}`);

fetch(`${self.serverUrl}/data`).then(
    (response) => response.text().then((text) => report('data', text)),
    () => report('data', 'blocked'),
);
// A request the server never answers (only if asked to), so that the test can see what becomes of it.
if (self.hang) fetch(`${self.serverUrl}/hang`).catch(() => {});
