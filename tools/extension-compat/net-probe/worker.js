// Runs in the extension's service worker; the server logs what each request carried, and these reports say what came back.
const base = (name) => `http://${name}:${'__PORT__'}`;
const granted = base('127.0.0.1'), other = base('localhost');
// Each report is awaited, so that `done` is the last thing the server sees.
const R = (k, v) => fetch(`${granted}/report?${k}=${encodeURIComponent(v)}`).catch(() => {});
const text = async (url, init) => { try { const r = await fetch(url, init); return r.status + ' ' + (await r.text()); } catch (e) { return 'error'; } };

(async () => {
    await R('set-default', await text(`${granted}/set?name=a`));
    await R('cookie-default', await text(`${granted}/cookie`));
    await R('cookie-include', await text(`${granted}/cookie`, { credentials: 'include' }));
    await R('cookie-omit', await text(`${granted}/cookie`, { credentials: 'omit' }));
    await R('set-include', await text(`${granted}/set?name=b`, { credentials: 'include' }));
    await R('cookie-after-include', await text(`${granted}/cookie`, { credentials: 'include' }));
    await R('other-set-include', await text(`${other}/set-cors?name=c`, { credentials: 'include' }));
    await R('other-cookie-include', await text(`${other}/cookie-cors`, { credentials: 'include' }));
    await R('spoofed-origin', await text(`${granted}/origin`, { headers: { Origin: 'chrome-extension://zzz' } }));
    await R('done', '1');
})();
