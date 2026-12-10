// An extension page: runs as the extension's own origin and speaks to the worker.
(async () => {
  const who = 'page';
  await report(who, 'start', { href: location.href, protocol: location.protocol });
  await runShape(who);
  await runMessaging(who);
  await report(who, 'done', true);
})();
