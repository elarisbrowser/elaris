// Runs in the service worker of an extension with the `storage` permission and reports one JSON object to the server.
const results = {};
// How the report leaves the worker. A harness whose engine cannot make requests from an extension's process swaps this line.
const send = (text) => fetch('http://127.0.0.1:__PORT__/report', { method: 'POST', body: text });
const note = (name, value) => { results[name] = value; };
const show = (value) => { try { return JSON.stringify(value) ?? 'undefined'; } catch (e) { return 'unserializable:' + e.message; } };
const local = chrome.storage.local, session = chrome.storage.session;

// A promise call, reported as what it resolved to or how it failed.
const p = async (fn) => { try { return { ok: await fn() }; } catch (e) { return { err: e.message, name: e.name }; } };
// A callback call, reported with what `lastError` held in the callback.
const cb = (fn) => new Promise((resolve) => {
    try {
        fn((result) => { const error = chrome.runtime.lastError; resolve({ result, lastError: error ? error.message : null }); });
    } catch (e) { resolve({ threw: e.message, name: e.name }); }
});

const events = [];
local.onChanged.addListener((changes) => events.push({ area: 'local-area', changes }));
session.onChanged.addListener((changes) => events.push({ area: 'session-area', changes }));
chrome.storage.onChanged.addListener((changes, area) => events.push({ area: 'global:' + area, changes }));
const settle = () => new Promise((resolve) => setTimeout(resolve, 100));

(async () => {
    note('surface', { storage: Object.keys(chrome.storage).sort(), local: Object.keys(local).sort(), session: Object.keys(session).sort(),
        sync: typeof chrome.storage.sync, managed: typeof chrome.storage.managed, QUOTA_BYTES: local.QUOTA_BYTES, sessionQuota: session.QUOTA_BYTES });
    await local.clear(); await settle(); events.length = 0;

    // set: values that are and are not JSON
    const sets = {
        plain: { a: 1, b: 'two', c: [1, 2], d: { e: null } },
        undef: { u: undefined },
        func: { f() {} },
        date: { dt: new Date(0) },
        nan: { n: NaN },
        inf: { i: Infinity },
        nested: { o: { x: [1, { y: null, z: undefined }] } },
        bigint: { big: 10n },
        symbol: { s: Symbol('x') },
        empty: {},
    };
    for (const [name, items] of Object.entries(sets)) {
        const r = await p(() => local.set(items));
        note('set:' + name, { r, stored: await p(() => local.get(null)) });
        await local.clear();
    }
    const cyclic = {}; cyclic.self = cyclic;
    note('set:cyclic', await p(() => local.set({ c: cyclic })));
    for (const [name, arg] of Object.entries({ five: 5, nul: null, arr: [1], str: 'x', undef: undefined })) {
        note('setarg:' + name, await p(() => local.set(arg)));
    }
    note('setcb:invalid', await cb((done) => local.set(5, done)));
    note('setcb:noargs', await cb((done) => local.set(done)));
    note('set:returns', { promise: (local.set({ q: 1 }) instanceof Promise), withCb: String(local.set({ q: 2 }, () => {})) });

    // get
    await local.clear(); await local.set({ a: 1, b: { c: 2 }, 'k y': 3 });
    for (const [name, arg] of Object.entries({ nul: null, str: 'a', arr: ['a', 'zz'], emptyArr: [], defaults: { a: 'd', zz: 'dz' }, emptyObj: {}, five: 5, boolean: true, nested: ['a', ['b']], dupArr: ['a', 'a'], missing: 'nope' })) {
        note('get:' + name, await p(() => local.get(arg)));
    }
    note('get:noargs', await p(() => local.get()));
    note('get:undefined', await p(() => local.get(undefined)));
    note('get:cbOnly', await cb((done) => local.get(done)));
    note('get:keyAndCb', await cb((done) => local.get('a', done)));
    note('get:badThenCb', await cb((done) => local.get(5, done)));
    note('get:defaultsUndefined', await p(() => local.get({ a: undefined, zz: undefined })));
    note('get:defaultsFunc', await p(() => local.get({ zz: () => 1 })));

    // getKeys and getBytesInUse
    note('getKeys', await p(() => local.getKeys()));
    for (const [name, arg] of Object.entries({ nul: null, emptyArr: [], a: 'a', ab: ['a', 'b'], missing: 'nope', five: 5 })) {
        note('bytes:' + name, await p(() => local.getBytesInUse(arg)));
    }
    note('bytes:noargs', await p(() => local.getBytesInUse()));

    // remove and clear
    await local.set({ r1: 1, r2: 2, r3: 3 });
    for (const [name, arg] of Object.entries({ str: 'r1', arr: ['r2', 'nope'], emptyArr: [], nul: null, five: 5, obj: { r3: 1 } })) {
        note('remove:' + name, await p(() => local.remove(arg)));
    }
    note('remove:noargs', await p(() => local.remove()));
    note('remove:after', await p(() => local.get(null)));
    await local.clear();

    // events: order against the callback, shape, and what fires nothing
    await settle(); events.length = 0;
    const order = [];
    await new Promise((resolve) => local.set({ ev: 1 }, () => { order.push('callback'); resolve(); }));
    events.forEach(() => {}); const atCallback = events.length;
    await settle();
    note('event:setNew', { eventsAtCallback: atCallback, events: events.slice() });
    events.length = 0;
    await local.set({ ev: 2 }); await settle(); note('event:setChange', events.slice()); events.length = 0;
    await local.set({ ev: 2 }); await settle(); note('event:setSame', events.slice()); events.length = 0;
    await local.set({ ev: { x: 1 } }); await local.set({ ev: { x: 1 } }); await settle(); note('event:setSameObject', events.slice()); events.length = 0;
    await local.set({ ev: 3, ev2: 4 }); await settle(); note('event:setTwo', events.slice()); events.length = 0;
    await local.remove('missing'); await settle(); note('event:removeMissing', events.slice()); events.length = 0;
    await local.remove(['ev', 'ev2', 'missing']); await settle(); note('event:removeTwo', events.slice()); events.length = 0;
    await local.clear(); await settle(); note('event:clearEmpty', events.slice()); events.length = 0;
    await local.set({ ev: 1 }); await settle(); events.length = 0;
    await local.clear(); await settle(); note('event:clear', events.slice()); events.length = 0;
    await session.set({ s: 1 }); await settle(); note('event:session', events.slice()); events.length = 0;
    await session.set({ s: undefined }); await settle(); note('event:sessionUndefined', events.slice()); events.length = 0;

    // session
    note('session:get', await p(() => session.get(null)));
    note('session:bytes', await p(() => session.getBytesInUse(null)));
    await session.set({ big: 'x'.repeat(100) });
    note('session:bytes100', await p(() => session.getBytesInUse(null)));
    await session.clear();

    // quota
    await local.clear();
    note('quota:local', await p(() => local.set({ big: 'x'.repeat(local.QUOTA_BYTES) })));
    note('quota:localJustUnder', await p(() => local.set({ big: 'x'.repeat(local.QUOTA_BYTES - 20) })));
    note('quota:localBytes', await p(() => local.getBytesInUse(null)));
    note('quota:localSecond', await p(() => local.set({ other: 'yy' })));
    note('quota:localAfter', await p(() => local.getKeys()));
    await local.clear();
    note('quota:localCb', await cb((done) => local.set({ big: 'x'.repeat(local.QUOTA_BYTES) }, done)));
    note('quota:session', await p(() => session.set({ big: 'x'.repeat(session.QUOTA_BYTES) })));
    note('quota:sessionAfter', await p(() => session.getBytesInUse(null)));
    await session.clear();

    // access levels, from a trusted context
    for (const [name, arg] of Object.entries({ trusted: { accessLevel: 'TRUSTED_CONTEXTS' }, both: { accessLevel: 'TRUSTED_AND_UNTRUSTED_CONTEXTS' }, bad: { accessLevel: 'NOPE' }, none: {}, five: 5, lower: { accessLevel: 'trusted_contexts' } })) {
        note('access:' + name, await p(() => session.setAccessLevel(arg)));
    }
    note('access:local', await p(() => local.setAccessLevel({ accessLevel: 'TRUSTED_CONTEXTS' })));
    await local.setAccessLevel({ accessLevel: 'TRUSTED_AND_UNTRUSTED_CONTEXTS' });
    await session.setAccessLevel({ accessLevel: 'TRUSTED_CONTEXTS' });

    // limits on keys
    note('keys:empty', await p(async () => { await local.set({ '': 1 }); return local.get(['']); }));
    note('keys:proto', await p(async () => { await local.set({ __proto__: 1, constructor: 2, toString: 3 }); return local.get(null); }));
    note('keys:unicode', await p(async () => { await local.set({ 'é💥': 1 }); return local.getBytesInUse('é💥'); }));
    await local.clear();
    // How values are converted: each is set alone and read back.
    const cyc = { v: 1 }; cyc.self = cyc;
    class X { constructor() { this.p = 1; } get g() { return 2; } }
    const conv = {
        arrUndef: [undefined, NaN, Infinity, () => 1, Symbol('s'), 1n, -0], toJSON: { toJSON() { return 5; } }, map: new Map([[1, 2]]), set: new Set([1]),
        u8: new Uint8Array([1, 2]), ab: new ArrayBuffer(2), cyc: { c: cyc }, negZero: -0, huge: 1e21, sparse: [1, , 3], inst: new X(), getter: { get g() { return 7; } },
        nullProto: Object.assign(Object.create(null), { z: 1 }), strObj: new String('s'), numObj: new Number(3), boolObj: new Boolean(false), regex: /x/g, err: new Error('e'),
        deep: (() => { let o = { l: 0 }; for (let i = 1; i < 200; i++) o = { l: i, o }; return o; })(), longKey: { ['k'.repeat(5000)]: 1 }, date: new Date(5), nan: NaN, inf: Infinity, undef: undefined,
    };
    for (const [name, value] of Object.entries(conv)) {
        await local.clear();
        const r = await p(() => local.set({ [name]: value }));
        const stored = await p(() => local.get(null));
        const text = show(stored);
        note('conv:' + name, { r, stored: text.length > 300 ? text.slice(0, 300) + '...(' + text.length + ')' : text });
    }
    // A `toJSON` inherited from a built-in prototype must not run when a value is stored or returned.
    for (const [name, host] of Object.entries({ array: Array.prototype, object: Object.prototype })) {
        await local.clear();
        let r, stored;
        host.toJSON = function () { return 'poisoned'; };
        try {
            r = await p(() => local.set({ v: { a: [1, [2]], b: { c: 3 } } }));
            stored = await p(() => local.get(null));
        } finally {
            delete host.toJSON;
        }
        // Serialised only now, so the report itself is not what `toJSON` changed.
        note('protoToJSON:' + name, { r, stored: show(stored) });
    }
    {
        await local.clear();
        let o = { l: 0 }; for (let i = 1; i < 300; i++) o = { l: i, o };
        const r = await p(() => local.set({ deep: o }));
        const stored = (await local.get('deep')).deep;
        let depth = 0, cursor = stored; while (cursor && typeof cursor === 'object') { depth++; cursor = cursor.o; }
        note('depth', { r, depth, bottom: show(cursor) });
        await local.clear();
    }
    note('done', 1);
    send(JSON.stringify(results));
})().catch((e) => send(JSON.stringify({ crashed: e.message + e.stack })));
