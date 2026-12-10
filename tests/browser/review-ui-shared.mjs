// Run with: DISCUSS_SHARED_BROWSER=1 cargo test --test relay shared_browser -- --nocapture
// The Rust fixture owns the loopback relay, launches an isolated copied CLI,
// and forwards browser HTTP over real publisher RequestFrame/ResponseFrame.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { launchBrowser } from './fixtures/launch-browser.mjs';

const publicUrl = process.env.SHARED_VIEWER_URL;
const localUrl = process.env.SHARED_LOCAL_URL;
const relayUrl = process.env.SHARED_RELAY_URL;
const maxResponseBytes = Number(process.env.SHARED_RESPONSE_LIMIT);
assert.ok(publicUrl && localUrl && relayUrl, 'run through the Rust relay fixture');
assert.ok(Number.isSafeInteger(maxResponseBytes) && maxResponseBytes > 0, 'fixture exposes the relay protocol response bound');
const endpoint = (base, path) => new URL(path, base);
const json = async (base, path) => (await fetch(endpoint(base, path))).json();

async function waitUntil(predicate, label) {
  for (let i = 0; i < 100; i++) {
    if (await predicate()) return;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  throw new Error(`Timed out waiting for ${label}`);
}

async function trackSocket(context) {
  await context.addInitScript(() => {
    window.__sharedSockets = [];
    const NativeSocket = window.WebSocket;
    window.WebSocket = class extends NativeSocket {
      constructor(...args) {
        super(...args);
        this.addEventListener('open', () => window.__sharedSockets.push('open'));
        this.addEventListener('close', event => window.__sharedSockets.push(event.code));
      }
    };
  });
}

test('two shared viewers receive the seeded page, draft, live take, and terminal Done', async () => {
  const viewer = endpoint(publicUrl, '/');
  // Use the bound listener for Node probes; Chromium opens the actual shared
  // origin. This avoids depending on the OS resolver for *.localhost in Node.
  const seeded = await fetch(endpoint(relayUrl, '/'));
  const html = Buffer.from(await seeded.arrayBuffer());
  const bytes = html.length;
  assert.equal(seeded.status, 200);
  assert.ok(bytes > 200_000, `seeded multi-file page too small: ${bytes}`);
  assert.ok(bytes <= maxResponseBytes, `seeded page is ${bytes} bytes; relay limit is ${maxResponseBytes}`);
  assert.ok(html.includes('<div id="root"'), 'the shared root serves the bundled review UI');
  console.log(`shared seeded HTML: ${bytes} bytes (protocol limit ${maxResponseBytes})`);

  const browser = await launchBrowser();
  try {
    const phone = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true, acceptDownloads: true });
    const desktop = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    for (const context of [phone, desktop]) {
      await trackSocket(context);
      await context.route('**/*', route => {
        if (new URL(route.request().url()).origin === viewer.origin) return route.continue();
        return route.abort(); // No production network or CDN requests.
      });
    }
    const page = await phone.newPage();
    const peer = await desktop.newPage();
    page.setDefaultTimeout(8000);
    peer.setDefaultTimeout(8000);
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    peer.on('pageerror', error => errors.push(error.message));
    const responses = await Promise.all([page.goto(viewer.href), peer.goto(viewer.href)]);
    assert.deepEqual(responses.map(response => response.status()), [200, 200]);
    await page.getByRole('heading', { name: 'First file' }).waitFor();
    await peer.getByRole('heading', { name: 'First file' }).waitFor();
    await page.getByRole('link', { name: 'Download file' }).waitFor();
    await peer.getByRole('link', { name: 'Download file' }).waitFor();
    await waitUntil(async () => (await page.evaluate(() => window.__sharedSockets)).includes('open') &&
      (await peer.evaluate(() => window.__sharedSockets)).includes('open'), 'both shared sockets');
    const files = page.getByRole('button', { name: 'Files', exact: true });
    await files.click();
    await page.getByRole('button', { name: 'checklist.md' }).last().click();
    await page.getByRole('heading', { name: 'Release checklist' }).waitFor();
    await page.getByRole('button', { name: 'Comment on block 2' }).tap();
    const composer = page.getByRole('textbox', { name: 'New comment' });
    const comment = 'Does the installed binary work through the shared link?';
    await composer.fill(comment);
    const state = await json(localUrl, '/api/state');
    const checklist = state.files.find(file => file.path.endsWith('checklist.md'));
    assert.ok(checklist);
    const downloadLink = page.getByRole('link', { name: 'Download file' });
    assert.equal(await downloadLink.getAttribute('href'), `/api/files/${encodeURIComponent(checklist.id)}/download`);
    const [download] = await Promise.all([page.waitForEvent('download'), downloadLink.click()]);
    assert.equal(download.suggestedFilename(), 'checklist.md');
    assert.deepEqual(await readFile(await download.path()), Buffer.from('# Release checklist\n\nCheck the installed binary.\n'));
    await waitUntil(async () => {
      const snapshot = await json(localUrl, '/api/state');
      return Object.values(snapshot.drafts.newThread).some(draft => draft.text === comment);
    }, 'server-backed draft');
    assert.equal((await fetch(endpoint(relayUrl, '/__fixture/reconnect'), { method: 'POST' })).status, 204);
    await waitUntil(async () => {
      const events = await page.evaluate(() => window.__sharedSockets);
      return events.includes(1012) && events.filter(event => event === 'open').length >= 2;
    }, 'a new socket after the fixture disconnect');
    assert.equal(await composer.inputValue(), comment, 'draft survives a transport reconnect');
    assert.equal((await page.evaluate(() => window.__sharedSockets)).includes(4410), false, 'transient close is not terminal');
    await page.getByRole('button', { name: 'Post comment' }).click();
    await page.getByText(comment, { exact: true }).waitFor();
    const created = (await json(localUrl, '/api/state')).threads.find(thread => thread.text === comment);
    assert.ok(created);
    assert.equal(created.fileId, checklist.id);
    assert.equal(created.anchorStart, 2);
    await peer.getByRole('button', { name: 'checklist.md' }).last().click();
    assert.equal(await peer.getByRole('link', { name: 'Download file' }).getAttribute('href'), `/api/files/${encodeURIComponent(checklist.id)}/download`);
    await peer.getByRole('button', { name: /#2 Check the installed binary/ }).click();
    await peer.getByText(comment, { exact: true }).waitFor();
    const take = await fetch(endpoint(localUrl, `/api/threads/${created.id}/takes`), {
      method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ text: 'Yes, it works offline.' }),
    });
    assert.equal(take.status, 200);
    await Promise.all([page, peer].map(tab => tab.getByText('Yes, it works offline.', { exact: true }).waitFor()));
    await page.getByRole('button', { name: 'Close Threads' }).click();
    await page.getByRole('button', { name: 'Done', exact: true }).click();
    await peer.getByText('Review complete', { exact: true }).waitFor();
    await Promise.all([page, peer].map(tab => tab.getByRole('link', { name: 'Download file' }).waitFor({ state: 'hidden' })));
    assert.ok((await peer.evaluate(() => window.__sharedSockets)).includes(4410), 'peer receives relay terminal close only after CliMessage::Done');
    assert.deepEqual(errors, []);
    await phone.close();
    await desktop.close();
  } finally {
    await browser.close();
  }
});
