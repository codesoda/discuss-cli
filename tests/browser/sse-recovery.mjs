// Run: PLAYWRIGHT_MODULE=/path/to/playwright/index.mjs node --test tests/browser/sse-recovery.mjs
// Exercises the bundled page and real API/WebSocket transport, not extracted handlers.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import { mkdtempSync, writeFileSync, rmSync, existsSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { launchBrowser } from './fixtures/launch-browser.mjs';

const root = path.resolve(import.meta.dirname, '../..');
const binary = process.env.DISCUSS_BIN || path.join(root, 'target/debug/discuss');

async function session(mode) {
  assert.ok(existsSync(binary), `Build the Discuss binary first: ${binary}`);
  const directory = mkdtempSync(path.join(os.tmpdir(), 'discuss-sse-recovery-'));
  const source = path.join(directory, 'review.md');
  writeFileSync(source, '# Review\n\nParagraph for a thread.\n');
  const child = spawn(binary, ['--no-open', '--no-save', ...(mode === 'pr' ? ['demo'] : [source])], {
    cwd: root, env: { ...process.env, HOME: directory, DISCUSS_LOG: '' }, stdio: ['ignore', 'pipe', 'pipe'],
  });
  let stderr = '';
  child.stderr.on('data', chunk => { stderr += chunk; });
  const info = await new Promise((resolve, reject) => {
    const lines = createInterface({ input: child.stdout });
    const timer = setTimeout(() => reject(new Error(`Timed out starting Discuss: ${stderr}`)), 20000);
    lines.once('line', line => {
      clearTimeout(timer); lines.close();
      try { resolve(JSON.parse(line)); } catch (error) { reject(error); }
    });
    child.once('exit', code => { clearTimeout(timer); reject(new Error(`Discuss exited ${code}: ${stderr}`)); });
  });
  assert.equal(info.kind, 'session.started');
  const url = mode === 'pr' ? info.payload.examplePrUrl : info.payload.apiBaseUrl;
  async function api(method, endpoint, body) {
    const response = await fetch(new URL(endpoint, url), {
      method, headers: { 'Content-Type': 'application/json' },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    });
    const json = await response.json();
    assert.ok(response.ok, `${method} ${endpoint}: ${response.status} ${JSON.stringify(json)}`);
    return json;
  }
  return {
    url, api,
    async thread(page) {
      if (mode === 'pr') {
        await page.waitForFunction(async () => {
          const state = await (await fetch('/api/state')).json();
          return state.prSession?.phase === 'reviewing' && state.threads.length > 0;
        });
        return (await api('GET', '/api/state')).threads[0].id;
      }
      return (await api('POST', '/api/threads', {
        anchorStart: 1, anchorEnd: 1, snippet: 'Review', text: 'Opening comment',
      })).id;
    },
    close() { child.kill(); rmSync(directory, { recursive: true, force: true }); },
  };
}

const card = (page, id) => page.locator(`.review-thread[data-thread-id=${JSON.stringify(id)}]`);
const message = (thread, kind, text) => thread.locator(`[data-message-kind="${kind}"]`).getByText(text, { exact: true });
const summary = page => page.getByRole('button', { name: /\d+ of \d+ resolved/ });
const note = thread => thread.getByRole('textbox', { name: 'Add note' });

async function visibleTake(page, threadId, text) {
  const take = message(card(page, threadId), 'take', text);
  await take.waitFor();
  assert.equal(await take.count(), 1);
}

async function expandAllThreads(page) {
  await summary(page).click();
  await page.getByRole('menuitemcheckbox', { name: 'Expand all threads', exact: true, checked: false }).click();
  await page.getByRole('menuitemcheckbox', { name: 'Collapse all threads', exact: true, checked: true }).waitFor();
  await page.keyboard.press('Escape');
}

async function browserPage(browser, url) {
  const context = await browser.newContext();
  await context.addInitScript(() => {
    window.__streams = [];
    const Original = window.WebSocket;
    window.WebSocket = class extends Original {
      constructor(...args) { super(...args); window.__streams.push(this); }
    };
  });
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  return { context, page, errors, url };
}

// Chromium's offline emulation leaves an open WebSocket connected, so the
// test owns the link: `drop()` closes it and refuses new connections until
// `restore()`.
async function controllableSocket(page) {
  let online = true;
  const open = new Set();
  await page.routeWebSocket('**/api/ws', socket => {
    if (!online) { socket.close(); return; }
    const server = socket.connectToServer();
    open.add({ socket, server });
  });
  return {
    drop() {
      online = false;
      for (const { socket, server } of open) { socket.close(); server.close(); }
      open.clear();
    },
    restore() { online = true; },
  };
}

test('initial snapshot-to-subscription gap recovers an agent take without reload', async () => {
  const s = await session('ordinary');
  const browser = await launchBrowser();
  try {
    const id = await s.thread();
    const { page, errors } = await browserPage(browser, s.url);
    let release;
    const gate = new Promise(resolve => { release = resolve; });
    let intercepted;
    const hit = new Promise(resolve => { intercepted = resolve; });
    await page.routeWebSocket('**/api/ws', async socket => {
      intercepted();
      await gate;
      socket.connectToServer();
    });
    const navigation = page.goto(s.url);
    await hit; // Server-rendered seed predates this mutation; no socket subscriber yet.
    const text = 'Agent take saved during initial subscription gap';
    await s.api('POST', `/api/threads/${id}/takes`, { text });
    release();
    await navigation;
    await expandAllThreads(page);
    await visibleTake(page, id, text);
    assert.deepEqual(errors, []);
  } finally { await browser.close(); s.close(); }
});

for (const mode of ['ordinary', 'pr']) {
  test(`${mode} disconnected page recovers missed agent take and reply on reconnect`, async () => {
    const s = await session(mode);
    const browser = await launchBrowser();
    try {
      const { page, errors } = await browserPage(browser, s.url);
      const link = await controllableSocket(page);
      await page.goto(s.url);
      const id = await s.thread(page);
      if (mode === 'pr') {
        const snapshot = await s.api('GET', '/api/state');
        const thread = snapshot.threads.find(thread => thread.id === id);
        await summary(page).click();
        await page.getByRole('menuitem').filter({ hasText: thread.snippet || thread.text }).first().click();
      } else {
        await expandAllThreads(page);
      }
      await page.waitForFunction(() => window.__streams?.at(-1)?.readyState === WebSocket.OPEN);
      link.drop();
      await page.waitForFunction(() => window.__streams.at(-1).readyState === WebSocket.CLOSED);
      const take = `Agent take while ${mode} stream was disconnected`;
      const reply = `Reply while ${mode} stream was disconnected`;
      await s.api('POST', `/api/threads/${id}/takes`, { text: take });
      await s.api('POST', `/api/threads/${id}/replies`, { text: reply });
      link.restore();
      await visibleTake(page, id, take);
      await message(card(page, id), 'reply', reply).waitFor();
      assert.ok(await page.evaluate(() => window.__streams.length) > 1, 'page opened a new socket');
      assert.deepEqual(errors, []);
    } finally { await browser.close(); s.close(); }
  });
}

test('snapshot overtaken by resolution and draft clear does not resurrect stale review state', async () => {
  const s = await session('ordinary');
  const browser = await launchBrowser();
  try {
    const id = await s.thread();
    await s.api('POST', '/api/drafts/followup', { threadId: id, text: 'Old server draft' });
    const { page, errors } = await browserPage(browser, s.url);
    await page.goto(s.url);
    await page.waitForFunction(() => window.__streams?.at(-1)?.readyState === WebSocket.OPEN);
    await expandAllThreads(page);
    assert.equal(await note(card(page, id)).inputValue(), 'Old server draft');
    // Capture the old snapshot, but hold its delivery while newer events arrive.
    let release;
    const gate = new Promise(resolve => { release = resolve; });
    let captured;
    const hit = new Promise(resolve => { captured = resolve; });
    let holding = false;
    await page.route('**/api/state', async route => {
      if (holding) return route.continue();
      holding = true;
      const response = await route.fetch();
      captured();
      await gate;
      await route.fulfill({ response });
    });
    // Deliver the same named invalidation as a lag signal over the live stream.
    // The production stream.sync handler drives the reconciliation.
    await page.evaluate(() => window.__streams.at(-1).dispatchEvent(
      new MessageEvent('message', { data: '{"kind":"stream.sync","payload":{}}' })));
    await hit;
    await s.api('POST', `/api/threads/${id}/resolve`, { decision: 'Fixed', resolvedBy: 'agent' });
    await s.api('DELETE', '/api/drafts/followup', { threadId: id });
    const delivered = page.waitForResponse(response => new URL(response.url()).pathname === '/api/state');
    release();
    await delivered;
    const thread = card(page, id);
    await thread.getByText('Resolved by agent: Fixed').waitFor();
    assert.equal(await thread.locator('textarea').inputValue(), '');
    assert.deepEqual(errors, []);
  } finally { await browser.close(); s.close(); }
});

test('remote draft clear overtakes held successful save response without resurrecting old text', async () => {
  const s = await session('ordinary');
  const browser = await launchBrowser();
  try {
    const id = await s.thread();
    const { page, errors } = await browserPage(browser, s.url);
    await page.goto(s.url);
    await page.waitForFunction(() => window.__streams?.at(-1)?.readyState === WebSocket.OPEN);
    await expandAllThreads(page);
    const textarea = note(card(page, id));
    let releaseSave;
    const saveGate = new Promise(resolve => { releaseSave = resolve; });
    let saved;
    const savedOnServer = new Promise(resolve => { saved = resolve; });
    await page.route('**/api/drafts/followup', async route => {
      if (route.request().method() !== 'POST') return route.continue();
      const response = await route.fetch();
      assert.equal(response.status(), 200);
      saved();
      await saveGate;
      await route.fulfill({ response });
    });
    await textarea.fill('Superseded saved draft');
    await savedOnServer;
    // The user stopped editing; a remote clear now supersedes the held success.
    await summary(page).focus();
    await s.api('DELETE', '/api/drafts/followup', { threadId: id });
    assert.equal((await s.api('GET', '/api/state')).drafts.followup[id], undefined);
    const delivered = page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/drafts/followup' && response.request().method() === 'POST');
    releaseSave();
    await delivered;
    await page.waitForFunction(id => {
      const thread = document.querySelector(`.review-thread[data-thread-id="${id}"]`);
      return thread?.querySelector('textarea')?.value === '';
    }, id);
    assert.equal(await textarea.inputValue(), '');
    assert.deepEqual(errors, []);
  } finally { await browser.close(); s.close(); }
});

test('in-flight reconciliation preserves dirty draft and pending optimistic reply through rollback', async () => {
  const s = await session('ordinary');
  const browser = await launchBrowser();
  try {
    const first = await s.thread();
    const second = await s.thread();
    const { page, errors } = await browserPage(browser, s.url);
    await page.goto(s.url);
    await page.waitForFunction(() => window.__streams?.at(-1)?.readyState === WebSocket.OPEN);
    await expandAllThreads(page);
    const firstThread = card(page, first);
    const secondThread = card(page, second);
    const firstInput = note(firstThread);
    const secondInput = note(secondThread);
    const dirtyText = 'Unsent follow-up stays in editor';
    let draftHit;
    const draftRequest = new Promise(resolve => { draftHit = resolve; });
    let releaseDraft;
    const draftGate = new Promise(resolve => { releaseDraft = resolve; });
    let draftAttempts = 0;
    await page.route('**/api/drafts/followup', async route => {
      if (route.request().method() !== 'POST') return route.continue();
      if (++draftAttempts > 1) return route.continue();
      draftHit(); await draftGate;
      await route.fulfill({ status: 503, contentType: 'application/json', body: '{"error":{"message":"offline"}}' });
    });
    await secondInput.fill(dirtyText);
    await draftRequest;

    let releaseSnapshot;
    const snapshotGate = new Promise(resolve => { releaseSnapshot = resolve; });
    let snapshotHit;
    const snapshotRequest = new Promise(resolve => { snapshotHit = resolve; });
    let snapshotHeld = false;
    await page.route('**/api/state', async route => {
      if (snapshotHeld) return route.continue();
      snapshotHeld = true;
      const response = await route.fetch(); snapshotHit();
      await snapshotGate; await route.fulfill({ response });
    });
    await page.evaluate(() => window.__streams.at(-1).dispatchEvent(
      new MessageEvent('message', { data: '{"kind":"stream.sync","payload":{}}' })));
    await snapshotRequest;

    let replyHit;
    const replyRequest = new Promise(resolve => { replyHit = resolve; });
    let rejectReply;
    const replyGate = new Promise(resolve => { rejectReply = resolve; });
    let replyAttempts = 0;
    await page.route(`**/api/threads/${first}/replies`, async route => {
      if (++replyAttempts > 1) return route.continue();
      replyHit(); await replyGate;
      await route.fulfill({ status: 503, contentType: 'application/json', body: '{"error":{"message":"offline"}}' });
    });
    const optimistic = 'Pending optimistic reply';
    await firstInput.fill(optimistic);
    await firstThread.getByRole('button', { name: 'Save', exact: true }).click();
    await replyRequest;
    const take = 'Take while optimistic reply is pending';
    await s.api('POST', `/api/threads/${first}/takes`, { text: take });
    const delivered = page.waitForResponse(response => new URL(response.url()).pathname === '/api/state');
    releaseSnapshot();
    await delivered;
    assert.equal(await secondInput.inputValue(), dirtyText);
    assert.equal(await message(firstThread, 'reply', optimistic).count(), 1);
    rejectReply();
    const replyFailure = firstThread.getByRole('alert').filter({ hasText: 'Could not save note.' });
    await replyFailure.waitFor();
    assert.equal(await firstInput.inputValue(), optimistic);
    await message(firstThread, 'reply', optimistic).waitFor({ state: 'detached' });
    await visibleTake(page, first, take);
    assert.equal(await secondInput.inputValue(), dirtyText);
    releaseDraft();
    const savedReply = page.waitForResponse(response => response.url().endsWith(`/api/threads/${first}/replies`) && response.ok());
    await replyFailure.getByRole('button', { name: 'Retry' }).click();
    await savedReply;
    await message(firstThread, 'reply', optimistic).waitFor();
    const replies = (await s.api('GET', '/api/state')).replies[first];
    assert.equal(replies.filter(reply => reply.text === optimistic).length, 1);
    await visibleTake(page, first, take);
    const draftRetry = secondThread.getByRole('alert').getByRole('button', { name: 'Retry' });
    await draftRetry.waitFor();
    assert.equal(await secondInput.inputValue(), dirtyText);
    await draftRetry.click();
    await page.waitForFunction(async ({ id, text }) => {
      const state = await (await fetch('/api/state')).json();
      return state.drafts.followup[id]?.text === text;
    }, { id: second, text: dirtyText });
    assert.deepEqual(errors, []);
  } finally { await browser.close(); s.close(); }
});

test('take adopted from a reconciliation snapshot clears activity and shows its toast', async () => {
  const s = await session('ordinary');
  const browser = await launchBrowser();
  try {
    const id = await s.thread();
    const { page, errors } = await browserPage(browser, s.url);
    await page.goto(s.url);
    await page.waitForFunction(() => window.__streams?.at(-1)?.readyState === WebSocket.OPEN);
    await s.api('POST', `/api/threads/${id}/activity`, { status: 'replying' });
    const thread = card(page, id);
    const heading = thread.getByRole('button', { name: '#1 Review', exact: true });
    await heading.click();
    await thread.getByRole('status', { name: 'Agent replying…' }).waitFor();
    await heading.click();
    const text = 'Take captured by the reconciliation snapshot';
    // Commit the take while the reconciliation fetch is in flight, so the
    // snapshot contains it and its buffered socket event is discarded as stale.
    let routed = false;
    await page.route('**/api/state', async route => {
      if (routed) return route.continue();
      routed = true;
      await s.api('POST', `/api/threads/${id}/takes`, { text });
      await route.fulfill({ response: await route.fetch() });
    });
    await page.evaluate(() => window.__streams.at(-1).dispatchEvent(
      new MessageEvent('message', { data: '{"kind":"stream.sync","payload":{}}' })));
    const toast = page.getByRole('group', { name: 'Agent reply notification' });
    await toast.getByText(text, { exact: true }).waitFor();
    assert.equal(await toast.count(), 1);
    await toast.getByRole('button', { name: /Agent replied/ }).click();
    await visibleTake(page, id, text);
    await thread.getByRole('status', { name: 'Agent replying…' }).waitFor({ state: 'detached' });
    assert.deepEqual(errors, []);
  } finally { await browser.close(); s.close(); }
});

test('typing a draft does not re-read state or rebuild the focused textarea', async () => {
  const s = await session('ordinary');
  const browser = await launchBrowser();
  try {
    const id = await s.thread();
    const { page, errors } = await browserPage(browser, s.url);
    await page.goto(s.url);
    await page.waitForFunction(() => window.__streams?.at(-1)?.readyState === WebSocket.OPEN);
    await expandAllThreads(page);
    let stateReads = 0;
    page.on('request', request => { if (new URL(request.url()).pathname === '/api/state') stateReads++; });
    const textarea = note(card(page, id));
    await textarea.evaluate(el => { el.dataset.original = 'yes'; });
    const text = 'Typed one key at a time';
    await textarea.pressSequentially(text, { delay: 15 });
    // Poll from Node so every /api/state request the page makes is counted.
    for (let i = 0; (await s.api('GET', '/api/state')).drafts.followup[id]?.text !== text; i++) {
      assert.ok(i < 100, 'draft never reached the server');
      await new Promise(resolve => setTimeout(resolve, 50));
    }
    await page.waitForTimeout(300);
    assert.equal(stateReads, 0, `draft typing triggered ${stateReads} state reads`);
    assert.equal(await textarea.evaluate(el => el.dataset.original), 'yes');
    assert.equal(await textarea.inputValue(), text);
    assert.deepEqual(errors, []);
  } finally { await browser.close(); s.close(); }
});

test('remote draft matching an earlier local value is not mistaken for our echo', async () => {
  const s = await session('ordinary');
  const browser = await launchBrowser();
  try {
    const id = await s.thread();
    const { page, errors } = await browserPage(browser, s.url);
    await page.goto(s.url);
    await page.waitForFunction(() => window.__streams?.at(-1)?.readyState === WebSocket.OPEN);
    await expandAllThreads(page);
    const textarea = note(card(page, id));
    const serverDraft = async () => (await s.api('GET', '/api/state')).drafts.followup[id]?.text;
    // Hold both writes after they commit, so Alpha and Beta share one dirty window.
    const gates = [];
    const extraWrites = [];
    await page.route('**/api/drafts/followup', async route => {
      if (route.request().method() !== 'POST') return route.continue();
      if (gates.length === 2) {
        extraWrites.push(route.request().postDataJSON().text);
        return route.continue();
      }
      const response = await route.fetch();
      const gate = {};
      gate.released = new Promise(resolve => { gate.release = resolve; });
      gates.push(gate);
      await gate.released;
      await route.fulfill({ response });
    });
    const held = async count => {
      for (let i = 0; gates.length < count; i++) {
        assert.ok(i < 200, `write ${count} never reached the server`);
        await new Promise(resolve => setTimeout(resolve, 25));
      }
    };
    await textarea.fill('Alpha');
    await held(1);
    await textarea.fill('Beta');
    gates[0].release();
    await held(2);
    assert.equal(await serverDraft(), 'Beta');
    await summary(page).focus();
    // Another client restores the earlier text while our write is unconfirmed.
    await s.api('POST', '/api/drafts/followup', { threadId: id, text: 'Alpha' });
    assert.equal(await serverDraft(), 'Alpha');
    gates[1].release();
    await page.waitForFunction(id =>
      document.querySelector(`.review-thread[data-thread-id="${id}"] textarea`)?.value === 'Alpha', id);
    await page.waitForTimeout(300);
    assert.deepEqual(extraWrites, []);
    assert.equal(await serverDraft(), 'Alpha');
    assert.deepEqual(errors, []);
  } finally { await browser.close(); s.close(); }
});
