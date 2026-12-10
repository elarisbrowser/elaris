// Reports what chrome.i18n returns, for comparison with Elaris.
const send = (obj) => fetch('http://127.0.0.1:__PORT__/report', { method: 'POST', body: JSON.stringify(obj) });
const call = (...args) => { try { const v = chrome.i18n.getMessage(...args); return v === undefined ? { undefined: true } : { value: v }; } catch (e) { return { threw: String(e.message) }; } };
(async () => {
  const names = ['hello', 'HELLO', 'MixedCase', 'mixedcase', 'onlyEn', 'colour', 'frOnly', 'ptOnly', 'ptbrOnly', 'extName', 'extDesc',
    'literal', 'caseMismatch', 'empty', 'trailingDollar', 'newline', 'extraKey', 'missing', '', '@@ui_locale',
    '@@extension_id', '@@bidi_dir', '@@bidi_reversed_dir', '@@bidi_start_edge', '@@bidi_end_edge', '@@UI_LOCALE', '@@nope'];
  const results = {};
  for (const name of names) results['get:' + name] = call(name);
  results['sub:greeting:array'] = call('greeting', ['Ann', 3]);
  results['sub:greeting:none'] = call('greeting');
  results['sub:greeting:one'] = call('greeting', 'Ann');
  results['sub:greeting:string'] = call('greeting', 'Ann');
  results['sub:greeting:number'] = call('greeting', 7);
  results['sub:greeting:null'] = call('greeting', null);
  results['sub:greeting:undefined'] = call('greeting', undefined);
  results['sub:greeting:obj'] = call('greeting', { a: 1 });
  results['sub:greeting:arrObj'] = call('greeting', [{ a: 1 }, null]);
  results['sub:direct:two'] = call('direct', ['A', 'B']);
  results['sub:direct:one'] = call('direct', 'A');
  results['sub:dollars'] = call('dollars', 'X');
  results['sub:nine'] = call('nine', ['1', '2', '3', '4', '5', '6', '7', '8', '9']);
  results['sub:nine:ten'] = call('nine', ['1', '2', '3', '4', '5', '6', '7', '8', '9', '10']);
  results['sub:ten'] = call('ten', ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j']);
  results['sub:hello:extra'] = call('hello', ['unused']);
  results['sub:id'] = call('id', 'a$1b');
  results['args:none'] = call();
  results['args:number'] = call(5);
  results['args:null'] = call(null);
  results['args:three'] = call('hello', 'a', 'b');
  results['uiLanguage'] = chrome.i18n.getUILanguage();
  results['acceptLanguages:promise'] = await chrome.i18n.getAcceptLanguages();
  results['acceptLanguages:callback'] = await new Promise((r) => chrome.i18n.getAcceptLanguages(r));
  results['detectLanguage'] = typeof chrome.i18n.detectLanguage;
  const manifest = chrome.runtime.getManifest();
  results['manifest'] = { name: manifest.name, description: manifest.description, default_locale: manifest.default_locale };
  results['surface'] = Object.keys(chrome.i18n).sort();
  await send({ done: 1, results });
})().catch((e) => send({ done: 1, crashed: String(e) }));
