// Sends one fact to the harness: who saw it, what it is called, and its value as JSON. Nothing here goes through
// chrome.runtime, so a messaging failure is still reported.
// Extension-origin contexts report to PROBE_EXTENSION_REPORT_URL when the harness sets one (Elaris answers that from its
// own package provider, as network requests from an extension's process are not allowed yet); everyone else, and a
// Chromium run, reports over HTTP to PROBE_REPORT_URL.
globalThis.report = function report(who, key, value) {
  const query = new URLSearchParams({ who, key, value: JSON.stringify(value === undefined ? '(undefined)' : value) });
  const own = location.protocol === 'chrome-extension:' && globalThis.PROBE_EXTENSION_REPORT_URL;
  return fetch(`${own || globalThis.PROBE_REPORT_URL}?${query}`, { mode: 'no-cors' }).catch(() => {});
};
