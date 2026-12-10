// Dependency-free CDP smoke test for issue #61 HTML prototype live updates.
// Usage: DISCUSS_URL=http://127.0.0.1:7791 CDP_URL=http://127.0.0.1:9226 FIXTURE_DIR=/tmp/discuss-fixture node tests/browser/html-live-update-smoke.mjs
// Start discuss with FIXTURE_DIR/prototype.html (a copy of examples/prototype.html) and --no-open --no-save.

import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';

const discussUrl = process.env.DISCUSS_URL || 'http://127.0.0.1:7791';
const cdpUrl = process.env.CDP_URL || 'http://127.0.0.1:9226';
const fixtureDir = process.env.FIXTURE_DIR;
if (!fixtureDir || !fs.existsSync(path.join(fixtureDir, 'prototype.html'))) {
  throw new Error('FIXTURE_DIR must contain the prototype.html passed to discuss');
}
const original = fs.readFileSync(path.join(fixtureDir, 'prototype.html'), 'utf8');
const button = '<button type="button" data-test="buy-team">Start trial</button>';
assert.ok(original.includes(button), 'unexpected prototype fixture');
const html = (label, withTarget = true) => original
  .replace('<h1>Ship reliable software, faster.</h1>', `<h1>${label}</h1>`)
  .replace(button, withTarget ? button : '');
const runtimeErrors = [];
const fetchFailedRequests = [];
const requestedUrls = new Map();
const sockets = [];

async function connect(webSocketDebuggerUrl) {
  const socket = new WebSocket(webSocketDebuggerUrl);
  sockets.push(socket);
  let nextId = 0;
  const pending = new Map();
  let send;
  socket.onmessage = event => {
    const message = JSON.parse(event.data);
    if (message.id && pending.has(message.id)) {
      const handlers = pending.get(message.id);
      pending.delete(message.id);
      if (message.error) handlers.reject(new Error(JSON.stringify(message.error)));
      else handlers.resolve(message.result);
    }
    if (message.method === 'Runtime.exceptionThrown') {
      runtimeErrors.push(message.params.exceptionDetails.exception?.description || message.params.exceptionDetails.text);
    }
    if (message.method === 'Network.requestWillBeSent') requestedUrls.set(message.params.requestId, message.params.request.url);
    if (message.method === 'Network.loadingFailed' && message.params.blockedReason === 'inspector') {
      const url = requestedUrls.get(message.params.requestId);
      if (url) fetchFailedRequests.push(url);
    }
    if (message.method === 'Fetch.requestPaused' && message.params.request.url.includes('/files/f-1?v=')) {
      fetchFailedRequests.push(message.params.request.url);
      send('Fetch.failRequest', { requestId: message.params.requestId, errorReason: 'BlockedByClient' }).catch(error => runtimeErrors.push(error.message));
    }
  };
  await new Promise((resolve, reject) => { socket.onopen = resolve; socket.onerror = reject; });
  send = (method, params = {}) => {
    const id = ++nextId;
    socket.send(JSON.stringify({ id, method, params }));
    return new Promise((resolve, reject) => pending.set(id, { resolve, reject }));
  };
  async function evaluate(expression) {
    const result = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (result.exceptionDetails) throw new Error(result.exceptionDetails.exception?.description || result.exceptionDetails.text);
    return result.result.value;
  }
  async function waitFor(expression, description, attempts = 150) {
    for (let i = 0; i < attempts; i++) {
      const value = await evaluate(expression);
      if (value) return value;
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    throw new Error(`Timed out waiting for ${description}: ${expression}`);
  }
  async function click(point) {
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', ...point, button: 'left', clickCount: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', ...point, button: 'left', clickCount: 1 });
  }
  async function center(selector) {
    return evaluate(`(() => {
      const rect = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect();
      return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
    })()`);
  }
  async function selectElement(selector) {
    await evaluate(`document.querySelector('.review-prototype-pane:not([hidden]) .prototype-frame').contentDocument.querySelector(${JSON.stringify(selector)}).click()`);
  }
  async function framePoint(selector) {
    return evaluate(`(() => {
      const frame = document.querySelector('.review-prototype-pane:not([hidden]) .prototype-frame');
      const outer = frame.getBoundingClientRect();
      const rect = frame.contentDocument.querySelector(${JSON.stringify(selector)}).getBoundingClientRect();
      return { x: outer.x + rect.x + rect.width / 2, y: outer.y + rect.y + rect.height / 2 };
    })()`);
  }
  return { send, evaluate, waitFor, click, center, framePoint, selectElement };
}

async function api(pathname, body) {
  const response = await fetch(`${discussUrl}${pathname}`, {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
  });
  if (!response.ok) throw new Error(`${pathname}: ${response.status} ${await response.text()}`);
  return response.json();
}
const state = async () => (await (await fetch(`${discussUrl}/api/state`)).json());
async function waitForState(predicate, description) {
  for (let i = 0; i < 150; i++) {
    const current = await state();
    if (predicate(current)) return current;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  throw new Error(`Timed out waiting for API state: ${description}`);
}
const frameText = label => `document.querySelector('.review-prototype-pane:not([hidden]) .prototype-frame')?.contentDocument?.querySelector('h1')?.textContent === ${JSON.stringify(label)}`;
const cardState = (id, orphaned) => `(() => {
  const card = document.querySelector('.review-thread[data-thread-id=${JSON.stringify(id)}]');
  const frame = document.querySelector('.review-prototype-pane:not([hidden]) .prototype-frame');
  const markers = frame?.contentDocument?.querySelector('[data-discuss-inspector]')?.getAttribute('data-discuss-marker-count');
  return !!card && markers === ${orphaned ? "'0'" : "'1'"};
})()`;
const attached = id => cardState(id, false);
const detached = id => cardState(id, true);
// The hook records the page event socket. __smokeDropStream() closes it and
// sends reconnect attempts to a closed port until __smokeRestoreStream(), so
// events sent meanwhile really are missed.
const eventSocketHook = `
  window.WebSocket = class SmokeSocket extends WebSocket {
    constructor(url, protocols) {
      const page = String(url).includes('/api/ws');
      super(page && window.__smokeStreamDown ? 'ws://127.0.0.1:1/' : url, protocols);
      if (page) window.__smokeSocket = this;
    }
  };
  window.__smokeDropStream = () => { window.__smokeStreamDown = true; window.__smokeSocket.close(); };
  window.__smokeRestoreStream = () => { window.__smokeStreamDown = false; };
`;
const online = { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 };
const offline = { offline: true, latency: 0, downloadThroughput: 0, uploadThroughput: 0 };
let secondTarget;
let browser;
try {
  const targets = await (await fetch(`${cdpUrl}/json`)).json();
  const target = targets.find(item => item.type === 'page');
  if (!target) throw new Error('Chrome exposes no page target');
  const first = await connect(target.webSocketDebuggerUrl);
  await first.send('Runtime.enable');
  await first.send('Page.enable');
  await first.send('Network.enable');
  // CDP offline does not close an already-open WebSocket, so the tests drop
  // the page stream through the hook.
  await first.send('Page.addScriptToEvaluateOnNewDocument', { source: eventSocketHook });
  await first.send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 760, deviceScaleFactor: 1, mobile: false });
  await first.send('Page.navigate', { url: discussUrl });
  await first.waitFor(`!!document.querySelector('.prototype-frame')?.contentDocument?.querySelector('[data-test="buy-team"]')`, 'initial prototype');
  await first.waitFor(`document.querySelector('.review-prototype-actions button[aria-pressed="true"]')?.textContent === 'Inspect'`, 'default Comment mode');
  await first.click(await first.framePoint('[data-test="buy-team"]'));
  await first.waitFor(`!!document.querySelector('#review-compose-text')`, 'element editor');
  await first.evaluate(`(() => {
    const input = document.querySelector('#review-compose-text');
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(input, 'Live update anchor');
    input.dispatchEvent(new Event('input', { bubbles: true }));
  })()`);
  await first.click(await first.center('.review-composer button[type="submit"]'));
  const created = await waitForState(s => s.threads?.length === 1 && s.threads[0].elementAnchor && !s.threads[0].orphaned, 'created element thread');
  const id = created.threads[0].id;
  await first.waitFor(`!!document.querySelector('.review-thread[data-thread-id=${JSON.stringify(id)}]')`, 'rendered thread card');

  const startingUrl = await first.evaluate('location.href');
  await first.evaluate(`document.querySelector('.review-prototype-panel').__smokeIdentity = true`);
  for (const label of ['First push', 'Second push', 'Final push']) await api('/api/source', { fileId: 'f-1', html: html(label) });
  await first.waitFor(frameText('Final push'), 'last of three rapid pushes');
  assert.equal(await first.evaluate(`document.querySelector('.review-prototype-panel').__smokeIdentity === true && location.href === ${JSON.stringify(startingUrl)}`), true, 'wrapper and top page remain mounted');
  await first.waitFor(attached(id), 'thread attached after rapid pushes');
  await api('/api/source', { fileId: 'f-1', html: html('', false) });
  await first.waitFor(detached(id), 'removed target detached in DOM');
  assert.equal((await waitForState(s => s.threads[0]?.orphaned, 'server detachment')).threads[0].orphaned, true);
  await api('/api/source', { fileId: 'f-1', html: html('Restored') });
  await first.waitFor(`${attached(id)} && ${frameText('Restored')}`, 'restored target reattached in DOM');
  await waitForState(s => s.threads[0] && !s.threads[0].orphaned, 'server reattachment');
  console.log('PASS rapid updates, wrapper identity, detach and reattach');

  // An ordinary click on another element must not move unsent text.
  await first.selectElement('h1');
  await first.waitFor(`!!document.querySelector('#review-compose-text')`, 'heading editor');
  await first.evaluate(`(() => {
    const input = document.querySelector('#review-compose-text');
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(input, 'Heading only');
    input.dispatchEvent(new Event('input', { bubbles: true }));
  })()`);
  await first.selectElement('[data-test="buy-team"]');
  await first.waitFor(`document.querySelector('.review-compose-anchor')?.textContent.includes('button')`, 'button editor');
  assert.equal(await first.evaluate(`document.querySelector('#review-compose-text').value`), '', 'normal reselection must not carry text');
  await first.selectElement('h1');
  await first.waitFor(`document.querySelector('#review-compose-text')?.value === 'Heading only'`, 'heading draft kept on its own element');
  const headingDraft = await waitForState(s => Object.values(s.drafts?.newThread || {})
    .some(draft => draft?.text === 'Heading only'), 'heading draft saved');
  const headingDraftKey = Object.entries(headingDraft.drafts.newThread)
    .find(([, draft]) => draft?.text === 'Heading only')[0];

  await first.selectElement('[data-test="buy-team"]');
  await first.waitFor(`document.querySelector('.review-compose-anchor')?.textContent.includes('button')`, 'second editor');
  await first.evaluate(`(() => {
    const input = document.querySelector('#review-compose-text');
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(input, 'Keep this across an update');
    input.dispatchEvent(new Event('input', { bubbles: true }));
  })()`);
  await api('/api/source', { fileId: 'f-1', html: html('Restored', false) });
  await first.waitFor(`document.querySelector('.review-prototype-actions [role="status"]')?.textContent.includes('Element is gone')`, 'missing editor anchor checked');
  assert.equal(await first.evaluate(`document.querySelector('.review-composer button[type="submit"]').disabled && document.querySelector('#review-compose-text').value === 'Keep this across an update'`), true);
  await first.click(await first.center('.review-composer button[type="submit"]'));
  assert.equal((await state()).threads.length, 1, 'disabled Save must not create a thread');
  await first.selectElement('h1');
  const joinedDraft = 'Heading only\n\nKeep this across an update';
  try {
    await first.waitFor(`document.querySelector('#review-compose-text')?.value === ${JSON.stringify(joinedDraft)}`, 'own heading draft precedes carried text');
  } catch (error) {
    throw new Error(`${error.message}; textarea=${JSON.stringify(await first.evaluate(`document.querySelector('#review-compose-text')?.value`))}; drafts=${JSON.stringify((await state()).drafts?.newThread)}`);
  }
  await waitForState(s => Object.entries(s.drafts?.newThread || {}).length === 1
    && s.drafts.newThread[headingDraftKey]?.text === joinedDraft, 'joined draft saved for heading with no button draft');
  await first.click(await first.center('.review-composer button[type="button"]'));
  console.log('PASS editor gating, unsent text and re-selection');

  // A failed iframe navigation must not permanently suppress a request for
  // the same source version. CDP blocking applies to the page's child frame.
  const previousVersion = (await state()).fileSourceVersions['f-1'];
  await first.send('Network.setBlockedURLs', { urls: [`${discussUrl}/files/f-1*`] });
  // Fetch interception guarantees a failed navigation when Network blocking
  // does not apply to this child frame in the installed Chromium build.
  await first.send('Fetch.enable', { patterns: [{ urlPattern: `*files/f-1*`, requestStage: 'Request' }] });
  try {
    await api('/api/source', { fileId: 'f-1', html: html('Retry after blocked frame') });
    await first.waitFor(`document.querySelector('.prototype-frame')?.src.includes('v=${previousVersion + 1}')`, 'blocked iframe load requested');
    for (let i = 0; i < 100 && !fetchFailedRequests.some(url => url.includes(`/files/f-1?v=${previousVersion + 1}`)); i++) {
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    assert.ok(fetchFailedRequests.some(url => url.includes(`/files/f-1?v=${previousVersion + 1}`)),
      `CDP actually failed the iframe request: ${JSON.stringify(fetchFailedRequests)}`);
    assert.equal(await first.evaluate(frameText('Retry after blocked frame')), false, 'blocked frame did not load new HTML');
  } finally {
    await first.send('Fetch.disable');
    await first.send('Network.setBlockedURLs', { urls: [] });
  }
  await first.evaluate(`window.__smokeSocket.close()`);
  let retryFailure;
  try {
    await first.waitFor(frameText('Retry after blocked frame'), 'iframe retries same version after stream.sync', 250);
    console.log('PASS blocked iframe navigation retries after stream.sync');
  } catch (error) { retryFailure = error; }

  const addedPath = path.join(fixtureDir, 'added.html');
  fs.writeFileSync(addedPath, html('Added file'));
  await first.send('Network.emulateNetworkConditions', offline);
  assert.equal(await first.evaluate(`window.__smokeSocket?.readyState === 1`), true, 'page stream is connected');
  await first.evaluate(`window.__smokeDropStream()`);
  let added;
  try {
    await api('/api/source', { fileId: 'f-1', html: html('Missed while offline') });
    added = await api('/api/files', { path: addedPath });
    assert.equal(await first.evaluate(`!document.querySelector('.review-tree button[title=${JSON.stringify(added.file.path)}]') && !(${frameText('Missed while offline')})`), true, 'offline tab has not received either update');
  } finally {
    await first.evaluate(`window.__smokeRestoreStream()`);
    await first.send('Network.emulateNetworkConditions', online);
  }
  await first.waitFor(`!!document.querySelector('.review-tree button[title=${JSON.stringify(added.file.path)}]')`, 'missed file recovered', 250);
  try {
    await first.waitFor(frameText('Missed while offline'), 'missed source recovered', 250);
  } catch (error) {
    const frame = await first.evaluate(`(() => {
      const node = document.querySelector('.review-prototype-pane:not([hidden]) .prototype-frame');
      return { src: node.src, requestedVersion: node.dataset.requestedVersion,
        loadedVersion: node.contentDocument?.querySelector('script[src*="discuss-inspect"]')?.dataset.discussSourceVersion,
        heading: node.contentDocument?.querySelector('h1')?.textContent };
    })()`);
    throw new Error(`${error.message}; frame=${JSON.stringify(frame)}; serverVersion=${(await state()).fileSourceVersions['f-1']}`);
  }
  await first.evaluate(`(() => {
    const path = ${JSON.stringify(added.file.path)};
    for (const folder of document.querySelectorAll('.review-tree button[aria-expanded="false"]')) {
      if (path.startsWith(folder.title + '/')) folder.click();
    }
  })()`);
  await first.click(await first.center(`.review-tree button[title=${JSON.stringify(added.file.path)}]`));
  try {
    await first.waitFor(frameText('Added file'), 'new file opens');
  } catch (error) {
    const details = await first.evaluate(`(() => ({
      active: document.querySelector('.review-tree button[aria-current="page"]')?.title,
      targetItems: [...document.querySelectorAll('.review-tree button[title=${JSON.stringify(added.file.path)}]')].map(item => {
        const r = item.getBoundingClientRect();
        return { rect: { x: r.x, y: r.y, width: r.width, height: r.height },
          hit: document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)?.outerHTML.slice(0, 120) };
      }),
      frames: [...document.querySelectorAll('.review-prototype-pane')].map(wrapper => ({
        path: wrapper.getAttribute('aria-label'), hidden: wrapper.hidden,
        src: wrapper.querySelector('iframe')?.src,
        heading: wrapper.querySelector('iframe')?.contentDocument?.querySelector('h1')?.textContent,
      })),
    }))()`);
    throw new Error(`${error.message}; details=${JSON.stringify(details)}`);
  }
  await api('/api/source', { fileId: 'f-1', html: html('Updated while inactive') });
  await first.click(await first.center(`.review-tree button[title=${JSON.stringify((await state()).files.find(file => file.id === 'f-1').path)}]`));
  await first.waitFor(frameText('Updated while inactive'), 'inactive file reloads on switch');
  console.log('PASS stream.sync recovery, added file and inactive update');

  const browserVersion = await (await fetch(`${cdpUrl}/json/version`)).json();
  browser = await connect(browserVersion.webSocketDebuggerUrl);
  secondTarget = (await browser.send('Target.createTarget', { url: 'about:blank' })).targetId;
  let secondInfo;
  for (let i = 0; i < 50 && !secondInfo; i++) {
    secondInfo = (await (await fetch(`${cdpUrl}/json`)).json()).find(item => item.id === secondTarget);
    if (!secondInfo) await new Promise(resolve => setTimeout(resolve, 100));
  }
  if (!secondInfo) throw new Error('Second CDP page target not found');
  const second = await connect(secondInfo.webSocketDebuggerUrl);
  await second.send('Runtime.enable');
  await second.send('Page.enable');
  await second.send('Network.enable');
  await second.send('Page.addScriptToEvaluateOnNewDocument', { source: eventSocketHook });
  await second.send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 760, deviceScaleFactor: 1, mobile: false });
  await second.send('Page.navigate', { url: discussUrl });
  await second.waitFor(frameText('Updated while inactive'), 'second tab initial version');
  await second.waitFor(`window.__smokeSocket?.readyState === 1`, 'second tab event stream');
  const oldVersion = await second.evaluate(`document.querySelector('.prototype-frame').contentDocument.querySelector('script[src*="discuss-inspect"]').dataset.discussSourceVersion`);
  await second.send('Network.emulateNetworkConditions', offline);
  await second.evaluate(`window.__smokeDropStream()`);
  try {
    await browser.send('Target.activateTarget', { targetId: target.id });
    await api('/api/source', { fileId: 'f-1', html: html('Missing in second tab', false) });
    await first.waitFor(detached(id), 'first tab detects detachment');
    await waitForState(s => s.threads[0]?.orphaned === true, 'first tab server detachment');
    await api('/api/source', { fileId: 'f-1', html: html('Latest restored') });
    await first.waitFor(`${attached(id)} && ${frameText('Latest restored')}`, 'first tab latest document');
    await waitForState(s => s.threads[0] && !s.threads[0].orphaned, 'latest server attachment');
    // The old iframe reports the wrong detached set. Verify it is still a real,
    // same-origin document before submitting that stale report while offline.
    const latestVersion = (await state()).fileSourceVersions['f-1'];
    const oldFrame = await second.evaluate(`(() => {
      const frame = document.querySelector('.review-prototype-pane:not([hidden]) .prototype-frame');
      const doc = frame?.contentDocument;
      return { origin: doc?.location.origin,
        version: doc?.querySelector('script[src*="discuss-inspect"]')?.dataset.discussSourceVersion,
        heading: doc?.querySelector('h1')?.textContent };
    })()`);
    assert.equal(oldFrame.origin, new URL(discussUrl).origin, 'stale frame is same-origin, not a chrome-error page');
    assert.equal(oldFrame.heading, 'Updated while inactive', 'stale frame still has the older HTML');
    assert.equal(Number(oldFrame.version), Number(oldVersion), 'stale frame still has its original version');
    assert.ok(Number(oldFrame.version) < latestVersion, 'stale frame document predates the server version');
    const staleResponse = await fetch(`${discussUrl}/api/anchors/resolve`, {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ fileId: 'f-1', sourceVersion: Number(oldFrame.version), detachedThreadIds: [id] }),
    });
    assert.equal(staleResponse.status, 409, 'server rejects the stale tab version');
    await second.evaluate(`document.querySelector('.prototype-frame').contentWindow.eval(${JSON.stringify(`parent.postMessage({type: 'discuss:anchors-resolved', sourceVersion: ${Number(oldVersion)}, detached: [${JSON.stringify(id)}]}, location.origin)`)})`);
  } finally {
    await second.evaluate(`window.__smokeRestoreStream()`);
    await second.send('Network.emulateNetworkConditions', online);
  }
  // The inspector resolves anchors in requestAnimationFrame, which Chrome
  // pauses in background tabs. Bring the second tab forward, as a reviewer
  // looking at it would, so its reloaded frame reports anchors.
  await browser.send('Target.activateTarget', { targetId: secondTarget });
  await second.waitFor(frameText('Latest restored'), 'second tab catches up', 250);
  try {
    await second.waitFor(attached(id), 'second tab latest attached state', 250);
  } catch (error) {
    const details = await second.evaluate(`(() => ({
      cards: [...document.querySelectorAll('.review-thread')].map(card => ({ id: card.dataset.threadId })),
      activeFile: document.querySelector('.review-tree button[aria-current="page"]')?.title,
      heading: document.querySelector('.review-prototype-pane:not([hidden]) .prototype-frame')?.contentDocument?.querySelector('h1')?.textContent,
    }))()`);
    throw new Error(`${error.message}; secondTab=${JSON.stringify(details)}; serverThreads=${JSON.stringify((await state()).threads)}`);
  }
  await new Promise(resolve => setTimeout(resolve, 300));
  assert.notEqual((await state()).threads[0].orphaned, true, 'stale tab must not overwrite latest anchor state');
  assert.deepEqual(runtimeErrors, [], 'no Runtime.exceptionThrown in either tab');
  console.log('PASS two-tab stale report rejected; no Runtime.exceptionThrown');
  if (retryFailure) throw retryFailure;
  console.log(JSON.stringify({ ok: true, threadId: id, addedFileId: added.file.id, checks: 5 }));
} finally {
  // The target was created by this test; do not close unrelated Chrome tabs.
  if (secondTarget) await browser.send('Target.closeTarget', { targetId: secondTarget });
  for (const socket of sockets) socket.close();
  fs.rmSync(path.join(fixtureDir, 'added.html'), { force: true });
}
