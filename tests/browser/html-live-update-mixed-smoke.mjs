// Mixed Markdown/HTML source-version regression against a running discuss session.
// Setup: D=$(mktemp -d); cp tests/browser/fixtures/mixed-notes.md "$D/notes.md"; cp examples/prototype.html "$D/"
// then start: discuss "$D/notes.md" "$D/prototype.html" --no-open --no-save --port 7791
// Usage: DISCUSS_URL=http://127.0.0.1:7791 CDP_URL=http://127.0.0.1:9226 FIXTURE_DIR=/tmp/discuss-fixture node tests/browser/html-live-update-mixed-smoke.mjs
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';

const discussUrl = process.env.DISCUSS_URL || 'http://127.0.0.1:7791';
const cdpUrl = process.env.CDP_URL || 'http://127.0.0.1:9226';
const fixtureDir = process.env.FIXTURE_DIR;
if (!fixtureDir || !['notes.md', 'prototype.html'].every(name => fs.existsSync(path.join(fixtureDir, name)))) {
  throw new Error('FIXTURE_DIR must contain notes.md and prototype.html passed to discuss');
}
const original = fs.readFileSync(path.join(fixtureDir, 'prototype.html'), 'utf8');
const html = label => original.replace('<h1>Ship reliable software, faster.</h1>', `<h1>${label}</h1>`);
assert.notEqual(html('Mixed push'), original, 'unexpected prototype fixture');
const sockets = [];
const errors = [];
const threadStatuses = [];

async function connect(url) {
  const socket = new WebSocket(url);
  sockets.push(socket);
  let nextId = 0;
  const pending = new Map();
  socket.onmessage = event => {
    const message = JSON.parse(event.data);
    if (message.id && pending.has(message.id)) {
      const handler = pending.get(message.id);
      pending.delete(message.id);
      if (message.error) handler.reject(new Error(JSON.stringify(message.error)));
      else handler.resolve(message.result);
    }
    if (message.method === 'Runtime.exceptionThrown') errors.push(message.params.exceptionDetails.exception?.description || message.params.exceptionDetails.text);
    if (message.method === 'Network.responseReceived' && new URL(message.params.response.url).pathname === '/api/threads') {
      threadStatuses.push(message.params.response.status);
    }
  };
  await new Promise((resolve, reject) => { socket.onopen = resolve; socket.onerror = reject; });
  const send = (method, params = {}) => {
    const id = ++nextId;
    socket.send(JSON.stringify({ id, method, params }));
    return new Promise((resolve, reject) => pending.set(id, { resolve, reject }));
  };
  const evaluate = async expression => {
    const result = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (result.exceptionDetails) throw new Error(result.exceptionDetails.exception?.description || result.exceptionDetails.text);
    return result.result.value;
  };
  const waitFor = async (expression, description) => {
    for (let i = 0; i < 200; i++) {
      const value = await evaluate(expression);
      if (value) return value;
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    throw new Error(`Timed out waiting for ${description}: ${expression}; last=${JSON.stringify(await evaluate(`({version:window.__smokeSourceVersion,reads:window.__smokeStateReads,syncs:window.__smokeSyncs,alerts:[...document.querySelectorAll('[role="alert"]')].map(node=>node.textContent)})`))}`);
  };
  const click = async selector => {
    const point = await evaluate(`(() => { const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', ...point, button: 'left', clickCount: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', ...point, button: 'left', clickCount: 1 });
  };
  return { send, evaluate, waitFor, click };
}

async function post(pathname, body) {
  const response = await fetch(`${discussUrl}${pathname}`, {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
  });
  if (response.status !== 200) throw new Error(`${pathname}: ${response.status} ${await response.text()}`);
  return response.json();
}
const state = async () => (await (await fetch(`${discussUrl}/api/state`)).json());
const online = { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 };
const offline = { offline: true, latency: 0, downloadThroughput: 0, uploadThroughput: 0 };

try {
  const target = (await (await fetch(`${cdpUrl}/json`)).json()).find(item => item.type === 'page');
  if (!target) throw new Error('Chrome exposes no page target');
  const page = await connect(target.webSocketDebuggerUrl);
  await page.send('Runtime.enable');
  await page.send('Page.enable');
  await page.send('Network.enable');
  await page.send('Page.addScriptToEvaluateOnNewDocument', { source: `
    const originalFetch = window.fetch;
    window.fetch = async (...args) => {
      const response = await originalFetch(...args);
      const url = args[0] instanceof Request ? args[0].url : args[0];
      if (new URL(url, location.href).pathname === '/api/state' && response.ok) {
        const originalText = response.text.bind(response);
        response.text = async () => {
          const body = await originalText();
          const snapshot = JSON.parse(body);
          // Let the page consume this snapshot before exposing its version to the test.
          window.__smokeStateReads = (window.__smokeStateReads || 0) + 1;
          setTimeout(() => { window.__smokeSourceVersion = snapshot.sourceVersion; }, 0);
          return body;
        };
      }
      return response;
    };
    // __smokeDropStream() closes the page event socket and sends reconnect
    // attempts to a closed port until __smokeRestoreStream().
    window.WebSocket = class SmokeSocket extends WebSocket {
      constructor(url, protocols) {
        const page = String(url).includes('/api/ws');
        super(page && window.__smokeStreamDown ? 'ws://127.0.0.1:1/' : url, protocols);
        if (page) {
          window.__smokeSocket = this;
          this.addEventListener('message', message => {
            const event = JSON.parse(message.data);
            if (event.kind === 'source.updated') window.__smokeSourceVersion = event.payload.sourceVersion;
            if (event.kind === 'stream.sync') window.__smokeSyncs = (window.__smokeSyncs || 0) + 1;
          });
        }
      }
    };
    window.__smokeDropStream = () => { window.__smokeStreamDown = true; window.__smokeSocket.close(); };
    window.__smokeRestoreStream = () => { window.__smokeStreamDown = false; };
  ` });
  await page.send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 760, deviceScaleFactor: 1, mobile: false });
  await page.send('Page.navigate', { url: discussUrl });
  const initial = await state();
  const markdownId = initial.files.find(file => file.path?.endsWith('/notes.md'))?.id;
  const htmlId = initial.files.find(file => file.path?.endsWith('/prototype.html'))?.id;
  assert.ok(markdownId && htmlId, `missing mixed files: ${JSON.stringify(initial.files)}`);
  const holdResponse = await fetch(`${discussUrl}/api/proposals/hold`, {
    method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ hold: false }),
  });
  assert.equal(holdResponse.status, 200, 'disable held Markdown pushes for stale-version check');
  const markdownItem = `.review-tree button[title=${JSON.stringify(initial.files.find(file => file.id === markdownId).path)}]`;
  const htmlItem = `.review-tree button[title=${JSON.stringify(initial.files.find(file => file.id === htmlId).path)}]`;
  await page.waitFor(`!!document.querySelector(${JSON.stringify(markdownItem)}) && !!document.querySelector('.review-document [data-anchor-idx]')`, 'markdown page');
  await page.waitFor(`window.__smokeSocket?.readyState === 1`, 'page event stream');

  async function comment(text, paragraphIndex) {
    const paragraph = `.review-document p[data-anchor-idx]:nth-of-type(${paragraphIndex + 1})`;
    await page.waitFor(`!!document.querySelector(${JSON.stringify(paragraph)})`, 'markdown paragraph');
    await page.evaluate(`document.querySelector(${JSON.stringify(paragraph)}).click()`);
    await page.waitFor(`!!document.querySelector('#review-compose-text')`, 'markdown comment editor');
    await page.evaluate(`(() => {
      const input = document.querySelector('#review-compose-text');
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(input, ${JSON.stringify(text)});
      input.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await page.waitFor(`document.querySelector('#review-compose-text')?.value === ${JSON.stringify(text)}`, 'draft input');
    const priorResponses = threadStatuses.length;
    await page.click('.review-composer button[type="submit"]');
    for (let i = 0; i < 100 && threadStatuses.length === priorResponses; i++) {
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    assert.equal(threadStatuses.length, priorResponses + 1, 'one UI Save request');
    await page.waitFor(`!!document.querySelector('.review-thread[data-reviewer-thread]')`, 'saved comment');
    const current = await state();
    assert.ok(current.threads.some(thread => thread.text === text && String(thread.fileId) === markdownId), `missing saved ${text}`);
    // POST /api/threads returns 200 with CreateThreadResponse, not 201.
    assert.equal(threadStatuses.at(-1), 200, `Markdown Save response for ${text}`);
    assert.equal(await page.evaluate(`!!document.querySelector('.review-composer [role="alert"]')`), false, 'no 409 error UI');
  }

  await post('/api/source', { fileId: htmlId, html: html('Inactive push') });
  await page.waitFor(`window.__smokeSourceVersion === ${(await state()).sourceVersion}`, 'inactive HTML event applied');
  await comment('After inactive HTML push', 0);
  console.log('PASS Markdown comment after inactive HTML push (200)');

  await page.click(htmlItem);
  await page.waitFor(`!!document.querySelector('.review-prototype-pane:not([hidden]) .prototype-frame')?.contentDocument?.querySelector('h1')`, 'HTML file active');
  await post('/api/source', { fileId: htmlId, html: html('Active push') });
  await page.waitFor(`document.querySelector('.review-prototype-pane:not([hidden]) .prototype-frame')?.contentDocument?.querySelector('h1')?.textContent === 'Active push'`, 'active HTML push');
  await page.click(markdownItem);
  await comment('After active HTML push', 1);
  console.log('PASS Markdown comment after active HTML push (200)');

  await page.send('Network.emulateNetworkConditions', offline);
  await page.evaluate(`window.__smokeDropStream()`);
  try {
    await post('/api/source', { fileId: htmlId, html: html('Missed HTML push') });
  } finally {
    await page.evaluate(`window.__smokeRestoreStream()`);
    await page.send('Network.emulateNetworkConditions', online);
  }
  await page.waitFor(`window.__smokeSyncs >= 2 && window.__smokeSocket?.readyState === 1`, 'reconnected stream.sync');
  await page.waitFor(`window.__smokeSourceVersion === ${(await state()).sourceVersion}`, 'missed HTML source version reconciled');
  await comment('After missed HTML push', 2);
  console.log('PASS Markdown comment after missed HTML push and stream.sync (200)');

  try {
    await page.evaluate(`window.__smokeDropStream()`);
    const originalMarkdown = fs.readFileSync(path.join(fixtureDir, 'notes.md'), 'utf8');
    const anchors = (await state()).threads.filter(thread => String(thread.fileId) === markdownId)
      .map(thread => ({ threadId: thread.id, anchorStart: thread.anchorStart, anchorEnd: thread.anchorEnd }));
    await post('/api/source', { fileId: markdownId, markdown: `${originalMarkdown}\nAgent update.\n`, threadAnchors: anchors });
    const paragraph = '.review-document p[data-anchor-idx]:nth-of-type(4)';
    await page.waitFor(`!!document.querySelector(${JSON.stringify(paragraph)})`, 'fourth markdown paragraph');
    await page.evaluate(`document.querySelector(${JSON.stringify(paragraph)}).click()`);
    await page.waitFor(`!!document.querySelector('#review-compose-text')`, 'stale comment editor');
    await page.evaluate(`(() => {
      const input = document.querySelector('#review-compose-text');
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(input, 'Must reject missed Markdown update');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await page.click('.review-composer button[type="submit"]');
    for (let i = 0; i < 100 && threadStatuses.length < 4; i++) await new Promise(resolve => setTimeout(resolve, 100));
    assert.equal(threadStatuses.at(-1), 409, 'missed Markdown update remains stale');
    await page.waitFor(`!!document.querySelector('.review-composer [role="alert"]')`, 'visible stale save error');
    assert.ok(!(await state()).threads.some(thread => thread.text === 'Must reject missed Markdown update'));
  } finally {
    await page.evaluate(`window.__smokeRestoreStream()`);
  }
  console.log('PASS missed Markdown push rejects stale UI Save (409 with error UI)');
  assert.deepEqual(threadStatuses, [200, 200, 200, 409], 'three saves and one stale rejection');
  assert.deepEqual(errors, [], 'no Runtime.exceptionThrown');
  console.log(JSON.stringify({ ok: true, checks: 4, threadStatuses }));
} finally {
  for (const socket of sockets) socket.close();
}
