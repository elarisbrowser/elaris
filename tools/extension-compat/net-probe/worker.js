// Runs in the extension's service worker; the server logs what each request carried, and these reports say what came back.
const base = (name) => `http://${name}:${'__PORT__'}`;
const granted = base('127.0.0.1'), other = base('localhost');
const R = (k, v) => fetch(`${granted}/report?${k}=${encodeURIComponent(v)}`).catch(() => {});
const text = async (url, init) => { try { const r = await fetch(url, init); return r.status + ' ' + (await r.text()); } catch (e) { return 'error'; } };

(async () => {
    R('set-default', await text(`${granted}/set?name=a`));
    R('cookie-default', await text(`${granted}/cookie`));
    R('cookie-include', await text(`${granted}/cookie`, { credentials: 'include' }));
    R('cookie-omit', await text(`${granted}/cookie`, { credentials: 'omit' }));
    R('set-include', await text(`${granted}/set?name=b`, { credentials: 'include' }));
    R('cookie-after-include', await text(`${granted}/cookie`, { credentials: 'include' }));
    R('other-set-include', await text(`${other}/set-cors?name=c`, { credentials: 'include' }));
    R('other-cookie-include', await text(`${other}/cookie-cors`, { credentials: 'include' }));
    R('spoofed-origin', await text(`${granted}/origin`, { headers: { Origin: 'chrome-extension://zzz' } }));
    R('done', '1');
})();
