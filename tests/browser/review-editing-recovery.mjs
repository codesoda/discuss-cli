// Run with: cargo build && node --test tests/browser/review-editing-recovery.mjs
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { copyFile, mkdtemp, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { test } from 'node:test';
import { launchBrowser } from './fixtures/launch-browser.mjs';

async function withReview(documents, run) {
  const directory = await mkdtemp(path.join(os.tmpdir(), 'discuss-edit-recovery-'));
  let child, exited, browser;
  try {
    const name = process.platform === 'win32' ? 'discuss.exe' : 'discuss';
    const binary = path.join(directory, name);
    await copyFile(process.env.DISCUSS_BIN || path.resolve(import.meta.dirname, '../../target/debug', name), binary);
    const inputs = await Promise.all(Object.entries(documents).map(async ([name, text]) => {
      const input = path.join(directory, name);
      await writeFile(input, text);
      return input;
    }));
    child = spawn(binary, ['--no-open', '--no-share', '--no-save', ...inputs], {
      cwd: directory, env: { ...process.env, HOME: directory, XDG_CONFIG_HOME: directory, PATH: '' },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    exited = once(child, 'close');
    exited.catch(() => {});
    let stderr = '';
    child.stderr.setEncoding('utf8');
    child.stderr.on('data', chunk => { stderr += chunk; });
    const lines = createInterface({ input: child.stdout });
    let timer;
    let url;
    try {
      url = await new Promise((resolve, reject) => {
        timer = setTimeout(() => reject(new Error(`Review did not start: ${stderr}`)), 10000);
        child.once('error', reject);
        lines.once('close', () => reject(new Error(`Review closed before readiness: ${stderr}`)));
        lines.on('line', line => {
          const event = JSON.parse(line);
          if (event.kind === 'session.started') resolve(new URL(event.payload.url));
        });
      });
    } finally {
      clearTimeout(timer);
      lines.close();
    }
    assert.equal(url.pathname, '/');
    assert.equal(url.search, '');
    assert.match(await (await fetch(url)).text(), /<div id="root"/);
    browser = await launchBrowser();
    await run(browser, url);
  } finally {
    try { await browser?.close(); } finally {
      if (child && child.exitCode === null && child.signalCode === null) child.kill();
      await exited?.catch(() => {});
      await rm(directory, { recursive: true, force: true });
    }
  }
}

async function openEditor(page, url) {
  await page.goto(url.href);
  await page.getByRole('button', { name: 'Mode: Comment' }).click();
  await page.getByRole('menuitem', { name: 'Edit', exact: true }).click();
  await page.getByRole('button', { name: 'Edit block 2' }).click();
  const editor = page.getByRole('textbox', { name: 'Edit block markdown' });
  await editor.waitFor();
  return editor;
}

const isPatch = route => new URL(route.request().url()).pathname === '/api/blocks/2'
  && route.request().method() === 'PATCH';
const stale = { status: 409, contentType: 'application/json', body: JSON.stringify({ error: { code: 'stale_source_version', message: 'Stale source version' } }) };

test('unchanged normalized CRLF block closes without PATCH', async () => {
  await withReview({ 'notes.md': '# Notes\n\nfirst\r\nsecond\n' }, async (browser, url) => {
    const page = await browser.newPage();
    page.setDefaultTimeout(8000);
    let patches = 0;
    await page.route('**/api/blocks/2', route => { patches++; return route.continue(); });
    const editor = await openEditor(page, url);
    assert.match(await editor.inputValue(), /first\r?\nsecond/);
    await editor.fill('first\nsecond');
    await editor.press('Control+Enter');
    await editor.waitFor({ state: 'hidden' });
    assert.equal(patches, 0);
    await page.close();
  });
});

test('stale response re-reads the same block once and retries through the real API', async () => {
  await withReview({ 'notes.md': '# Notes\n\nOriginal block.\n' }, async (browser, url) => {
    const page = await browser.newPage();
    page.setDefaultTimeout(8000);
    let patches = 0, reads = 0;
    await page.route('**/api/blocks/2?*', route => { reads++; return route.continue(); });
    await page.route('**/api/blocks/2', route => {
      if (!isPatch(route)) return route.continue();
      patches++;
      return patches === 1 ? route.fulfill(stale) : route.continue();
    });
    const editor = await openEditor(page, url);
    assert.equal(reads, 1);
    await editor.fill('Saved after stale retry.');
    await editor.press('Control+Enter');
    await editor.waitFor({ state: 'hidden' });
    await page.locator('#doc-content p').getByText('Saved after stale retry.').waitFor();
    assert.equal(reads, 2, 'one identity re-read');
    assert.equal(patches, 2, 'one stale PATCH then one real retry');
    const block = await (await fetch(new URL('/api/blocks/2?fileId=f-1', url))).json();
    assert.equal(block.markdown, 'Saved after stale retry.');
    await page.close();
  });
});

test('changed target on stale re-read keeps draft and blocks later blur and shortcut', async () => {
  await withReview({ 'notes.md': '# Notes\n\nOriginal block.\n' }, async (browser, url) => {
    const page = await browser.newPage();
    page.setDefaultTimeout(8000);
    let patches = 0, reads = 0;
    await page.route('**/api/blocks/2?*', async route => {
      reads++;
      if (reads === 1) return route.continue();
      const response = await route.fetch();
      const block = await response.json();
      return route.fulfill({ response, json: { ...block, markdown: 'Different target.' } });
    });
    await page.route('**/api/blocks/2', route => {
      if (!isPatch(route)) return route.continue();
      patches++;
      return route.fulfill(stale);
    });
    const editor = await openEditor(page, url);
    await editor.fill('Keep my changed-target draft.');
    await editor.press('Control+Enter');
    await page.getByText('This block changed or moved.', { exact: false }).waitFor();
    assert.equal(await editor.inputValue(), 'Keep my changed-target draft.');
    assert.equal(patches, 1);
    await editor.press('Control+Enter');
    await editor.blur();
    assert.equal(await editor.inputValue(), 'Keep my changed-target draft.');
    assert.equal(patches, 1, 'conflict prevents subsequent shortcut and blur PATCHes');
    assert.equal(reads, 2, 'one re-read, no rebase');
    await page.close();
  });
});

test('failed in-flight PATCH preserves its draft across a file switch', async () => {
  await withReview({ 'one.md': '# One\n\nOriginal block.\n', 'two.md': '# Two\n\nOther block.\n' }, async (browser, url) => {
    const page = await browser.newPage();
    page.setDefaultTimeout(8000);
    const pageErrors = [];
    page.on('pageerror', error => pageErrors.push(error.message));
    let releasePatch;
    const held = new Promise(resolve => { releasePatch = resolve; });
    let patchStarted;
    const started = new Promise(resolve => { patchStarted = resolve; });
    let patches = 0;
    await page.route('**/api/blocks/2', async route => {
      if (!isPatch(route)) return route.continue();
      patches++;
      patchStarted();
      await held;
      return route.fulfill({ status: 503, contentType: 'application/json', body: JSON.stringify({ error: { code: 'unavailable', message: 'Offline' } }) });
    });
    const editor = await openEditor(page, url);
    await editor.fill('Keep this in-flight draft.');
    await editor.press('Control+Enter');
    await started;
    try {
      await page.getByRole('navigation', { name: 'Files' }).getByRole('button', { name: /two\.md/ }).click();
      await page.getByRole('heading', { name: 'Two' }).waitFor();
    } finally {
      const failure = page.waitForResponse(response => new URL(response.url()).pathname === '/api/blocks/2'
        && response.request().method() === 'PATCH' && response.status() === 503);
      releasePatch();
      await failure;
    }
    await page.getByRole('navigation', { name: 'Files' }).getByRole('button', { name: /one\.md/ }).click();
    assert.deepEqual(pageErrors, [], 'switching back must not crash the review UI');
    await editor.waitFor();
    assert.equal(await editor.inputValue(), 'Keep this in-flight draft.');
    await page.getByRole('button', { name: 'Retry save' }).waitFor();
    assert.equal(patches, 1, 'switching files did not issue another PATCH');
    await page.close();
  });
});
