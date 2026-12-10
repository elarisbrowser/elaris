// Content script on the test page: reports the URLs and which of them a web page can load.
(async () => {
  const send = (obj) => fetch('http://127.0.0.1:__PORT__/report', { method: 'POST', body: JSON.stringify(obj) });
  const dynUrl = chrome.runtime.getURL('dyn.js');
  const statUrl = chrome.runtime.getURL('static.js');
  const privUrl = chrome.runtime.getURL('private.js');
  const idOf = (url) => new URL(url).host;
  const realId = chrome.runtime.id;
  const load = (url) => new Promise((resolve) => {
    const s = document.createElement('script');
    s.src = url; s.onload = () => resolve('loaded'); s.onerror = () => resolve('blocked');
    document.head.append(s);
  });
  const withHost = (url, host) => { const u = new URL(url); u.host = host; return u.href; };
  const results = {
    urls: { dyn: dynUrl, stat: statUrl, priv: privUrl },
    dynamicHostIsRealId: idOf(dynUrl) === realId,
    staticHostIsRealId: idOf(statUrl) === realId,
    privHostIsRealId: idOf(privUrl) === realId,
    load: {
      dynViaGetURL: await load(dynUrl),
      dynViaRealId: await load(withHost(dynUrl, realId)),
      staticViaGetURL: await load(statUrl),
      staticViaDynamicHost: await load(withHost(statUrl, idOf(dynUrl))),
      privViaRealId: await load(withHost(privUrl, realId)),
      privViaDynamicHost: await load(withHost(privUrl, idOf(dynUrl))),
    },
  };
  await send({ content: results });
  // Hand the dynamic host to the worker through the page so it can open pages by both names.
  await send({ dynamicHost: idOf(dynUrl) });
})();
