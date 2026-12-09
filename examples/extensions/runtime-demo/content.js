// A content script: an isolated world of the page. It sees the page's DOM and nothing of its scripts.
(async () => {
  const who = 'content';
  await report(who, 'start', { page: location.href, pageGlobals: typeof window.pageSecret, chromeRuntimeId: typeof chrome.runtime.id });
  await runShape(who);
  await runMessaging(who);
  await report(who, 'done', true);
})();
