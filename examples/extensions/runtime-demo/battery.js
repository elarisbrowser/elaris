// The checks every context runs, then the messaging ones a client runs against the worker. Each result is a plain value
// so the same script gives comparable output in Chromium and in Elaris.

const call = (fn) => {
  try {
    return { returned: fn() };
  } catch (error) {
    return { threw: `${error.name}: ${error.message}` };
  }
};

globalThis.runShape = async function runShape(who) {
  const runtime = chrome.runtime;
  await report(who, 'runtime-members', {
    id: typeof runtime.id,
    getURL: typeof runtime.getURL,
    getManifest: typeof runtime.getManifest,
    sendMessage: typeof runtime.sendMessage,
    connect: typeof runtime.connect,
    onMessage: typeof runtime.onMessage,
    onConnect: typeof runtime.onConnect,
    getContexts: typeof runtime.getContexts,
    reload: typeof runtime.reload,
    onInstalled: typeof runtime.onInstalled,
    onStartup: typeof runtime.onStartup,
    // Not implemented in Elaris: external messaging and native messaging must stay undefined.
    onMessageExternal: typeof runtime.onMessageExternal,
    onConnectExternal: typeof runtime.onConnectExternal,
    connectNative: typeof runtime.connectNative,
    sendNativeMessage: typeof runtime.sendNativeMessage,
  });
  await report(who, 'unsupported-namespaces', {
    storage: typeof chrome.storage,
    scripting: typeof chrome.scripting,
    permissions: typeof chrome.permissions,
  });
  await report(who, 'identity', {
    idIsString: typeof runtime.id === 'string' && runtime.id.length === 32,
    manifestName: runtime.getManifest().name,
    manifestVersion: runtime.getManifest().version,
    manifestIsACopy: runtime.getManifest() !== runtime.getManifest(),
    url: runtime.getURL('a/b.html'),
    urlSlash: runtime.getURL('/a/b.html'),
    urlEmpty: runtime.getURL(''),
    sameOrigin: runtime.getURL('x').startsWith(`chrome-extension://${runtime.id}/`),
    lastError: String(runtime.lastError),
  });
  await report(who, 'invalid-calls', {
    getURLNumber: call(() => runtime.getURL(1)),
    sendMessageNoArgs: call(() => runtime.sendMessage()),
    sendMessageTooMany: call(() => runtime.sendMessage(1, 2, 3, 4, 5)),
    addListenerString: call(() => runtime.onMessage.addListener('x')),
    connectBadInfo: call(() => runtime.connect({ name: 5 })),
  });
  const listener = () => {};
  const events = [];
  runtime.onMessage.addListener(listener);
  events.push(runtime.onMessage.hasListener(listener), runtime.onMessage.hasListeners());
  runtime.onMessage.removeListener(listener);
  events.push(runtime.onMessage.hasListener(listener), runtime.onMessage.hasListeners());
  await report(who, 'event-api', events);
  const contexts = typeof runtime.getContexts === 'function'
    ? await runtime.getContexts({}).then((list) => list.map((c) => ({ type: c.contextType, hasDocumentId: 'documentId' in c, frameId: c.frameId, incognito: c.incognito })).sort((a, b) => a.type.localeCompare(b.type)), (e) => `rejected: ${e.message}`)
    : 'unavailable';
  await report(who, 'contexts', contexts);
};

// What a context sends the worker, and what comes back. A client runs it; the worker answers in worker.js.
globalThis.runMessaging = async function runMessaging(who) {
  const send = (message) => new Promise((resolve) => {
    chrome.runtime.sendMessage(message, (response) => resolve({ response, lastError: chrome.runtime.lastError?.message ?? null }));
  });
  const sendPromise = (message) => chrome.runtime.sendMessage(message).then((response) => ({ response }), (error) => ({ rejected: error.message }));

  await report(who, 'cb-echo', await send({ type: 'echo', value: [1, 'two', { three: null }] }));
  await report(who, 'promise-echo', await sendPromise({ type: 'echo', value: 'promise' }));
  await report(who, 'async-response', await send({ type: 'async' }));
  await report(who, 'multi-listener', await send({ type: 'multi' }));
  await report(who, 'listener-returns-nothing', await send({ type: 'silent' }));
  await report(who, 'listener-returns-promise', await send({ type: 'returns-promise' }));
  await report(who, 'second-response-ignored', await send({ type: 'twice' }));
  await report(who, 'listener-throws', await send({ type: 'throws' }));
  await report(who, 'respond-undefined', await send({ type: 'undefined' }));
  await report(who, 'string-message', await send('just a string'));
  await report(who, 'null-message', await send(null));
  await report(who, 'rejected-promise', await sendPromise({ type: 'silent' }));
  await report(who, 'sender-of-message', await send({ type: 'sender' }));

  const circular = {};
  circular.self = circular;
  await report(who, 'serialize-circular', call(() => chrome.runtime.sendMessage(circular, () => {})));
  await report(who, 'serialize-bigint', call(() => chrome.runtime.sendMessage({ n: 1n }, () => {})));
  await report(who, 'serialize-odd-values', await send({ type: 'echo', value: { f() {}, s: Symbol('x'), u: undefined, d: new Date(0), nan: NaN, inf: Infinity, nested: [undefined] } }));
  await report(who, 'extension-id-explicit-own', await new Promise((resolve) => {
    chrome.runtime.sendMessage(chrome.runtime.id, { type: 'echo', value: 'explicit' }, (response) => resolve({ response, lastError: chrome.runtime.lastError?.message ?? null }));
  }));
  await report(who, 'extension-id-foreign', await new Promise((resolve) => {
    chrome.runtime.sendMessage('p'.repeat(32), { type: 'echo' }, (response) => resolve({ response, lastError: chrome.runtime.lastError?.message ?? null }));
  }));

  const connectInfo = await new Promise((resolve) => {
    const port = chrome.runtime.connect({ name: 'probe-port' });
    const seen = { name: port.name, senderOnConnectingSide: port.sender === undefined, messages: [] };
    port.onMessage.addListener((message) => {
      seen.messages.push(message);
      if (message.stage === 'echo') port.postMessage({ stage: 'bye' });
    });
    port.onDisconnect.addListener(() => {
      seen.disconnectedByWorker = true;
      seen.lastErrorOnDisconnect = chrome.runtime.lastError?.message ?? null;
      seen.postAfterDisconnect = call(() => port.postMessage({ late: true }));
      resolve(seen);
    });
    port.postMessage({ stage: 'hello', who });
  });
  await report(who, 'port-roundtrip', connectInfo);

  const clientDisconnect = await new Promise((resolve) => {
    const port = chrome.runtime.connect();
    port.onMessage.addListener(() => {
      port.disconnect();
      setTimeout(() => resolve({ name: port.name, disconnectedLocally: true }), 200);
    });
    port.postMessage({ stage: 'hello', who });
  });
  await report(who, 'port-client-disconnect', clientDisconnect);
};
