// Calls chrome.tabs and chrome.windows and reports what came back. The report leaves through the package (the host
// records it), because an extension's process makes no network requests here.
const send = (value) =>
  fetch('chrome-extension://' + chrome.runtime.id + '/report?' + encodeURIComponent(JSON.stringify(value)));
const refused = (promise) => promise.then(() => 'resolved', (error) => error.message);

(async () => {
  const out = {};
  out.query = await chrome.tabs.query({});
  out.active = await chrome.tabs.query({ active: true });
  out.byTitle = (await chrome.tabs.query({ title: 'Title*' })).length;
  out.gone = await refused(chrome.tabs.get(404));
  out.private = await refused(chrome.tabs.get(3));
  out.created = await chrome.tabs.create({ url: 'https://created.test/' });
  out.updated = await chrome.tabs.update(2, { muted: true });
  await chrome.tabs.reload(1, { bypassCache: true });
  await chrome.tabs.remove([2]);
  out.window = await chrome.windows.getLastFocused({ populate: true });
  out.windows = (await chrome.windows.getAll()).length;
  out.script = await refused(chrome.tabs.create({ url: 'javascript:alert(1)' }));
  out.constants = [chrome.tabs.TAB_ID_NONE, chrome.windows.WINDOW_ID_NONE, chrome.windows.WINDOW_ID_CURRENT];
  out.absent = [typeof chrome.tabs.captureVisibleTab, typeof chrome.tabs.sendMessage, typeof chrome.tabs.onUpdated];
  await send(out);
})().catch((error) => send({ crashed: String(error) }));
