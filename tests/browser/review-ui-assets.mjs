// Run with: cargo build && node --test tests/browser/review-ui-assets.mjs
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { copyFile, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { test } from 'node:test';
import { launchBrowser } from './fixtures/launch-browser.mjs';
import { fakeVoiceRecorder } from './fixtures/fake-voice.mjs';

const source = `# Bundled review assets

\`\`\`rust
fn main() { println!("hello"); }
\`\`\`

\`\`\`py
print("hello")
\`\`\`

\`\`\`diff-typescript
-const answer: number = 41;
+const answer: number = 42;
\`\`\`

\`\`\`bash
if true; then
  printf '%s\\n' 'works offline'
fi
\`\`\`

\`\`\`mermaid
flowchart LR
  A[Read] --> B[Review]
\`\`\`
`;

async function readyUrl(child) {
  let stderr = '';
  child.stderr.setEncoding('utf8');
  child.stderr.on('data', chunk => { stderr += chunk; });
  const lines = createInterface({ input: child.stdout });
  let timer;
  try {
    return await new Promise((resolve, reject) => {
      timer = setTimeout(() => reject(new Error(`Review did not start: ${stderr}`)), 10000);
      child.once('error', reject);
      lines.once('close', () => reject(new Error(`Review process closed before readiness: ${stderr}`)));
      lines.on('line', line => {
        const event = JSON.parse(line);
        if (event.kind === 'session.started') resolve(event.payload.url);
      });
    });
  } finally {
    clearTimeout(timer);
    lines.close();
  }
}

async function withReview(documents, flags, run, config) {
  const temporary = await mkdtemp(path.join(os.tmpdir(), 'discuss-ui-assets-'));
  let browser, child, exited;
  try {
    const name = process.platform === 'win32' ? 'discuss.exe' : 'discuss';
    const binary = path.join(temporary, name);
    await copyFile(process.env.DISCUSS_BIN || path.resolve(import.meta.dirname, '../../target/debug', name), binary);
    if (config) await writeFile(path.join(temporary, 'discuss.config.toml'), config);
    const inputs = await Promise.all(Object.entries(documents).map(async ([filename, text]) => {
      const input = path.join(temporary, filename);
      await writeFile(input, text);
      return input;
    }));
    child = spawn(binary, ['--no-open', '--no-save', '--no-share', ...flags, ...inputs], {
      cwd: temporary,
      env: { ...process.env, HOME: temporary, XDG_CONFIG_HOME: temporary, PATH: '' },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    exited = once(child, 'close');
    exited.catch(() => {});
    const url = new URL(await readyUrl(child));
    // The temporary preview route must not change the legacy default.
    assert.match(await (await fetch(url)).text(), /data-prism-theme="light"/);
    url.searchParams.set('ui', 'next');
    browser = await launchBrowser();
    await run(browser, url, temporary);
  } finally {
    try {
      await browser?.close();
    } finally {
      if (child && child.exitCode === null && child.signalCode === null) child.kill();
      await exited?.catch(() => {});
      await rm(temporary, { recursive: true, force: true });
    }
  }
}

test('a copied binary serves bundled highlighting and Mermaid without external requests', async () => {
  await withReview({ 'bundle.md': source }, [], async (browser, url) => {
    const context = await browser.newContext();
    const external = [];
    await context.route('**/*', route => {
      const request = new URL(route.request().url());
      if (request.origin === url.origin) return route.continue();
      external.push(request.href);
      return route.abort();
    });
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    const response = await page.goto(url.href);
    assert.equal(response.status(), 200);
    const document = page.locator('#doc-content');
    await document.getByRole('heading', { name: 'Bundled review assets' }).waitFor();
    await document.locator('code.language-rust .token.keyword').first().waitFor();
    await document.locator('code.language-py .token.string').first().waitFor();
    await document.locator('code.language-diff-typescript .token.inserted-sign').waitFor();
    await document.locator('code.language-bash .token.keyword').first().waitFor();
    await document.locator('pre[data-mermaid="rendered"] svg').waitFor();
    assert.equal(await document.locator('pre[data-mermaid] .line-numbers-rows').count(), 0);
    assert.equal(await document.locator('code.language-rust .line-numbers-rows').count(), 1);
    assert.deepEqual(external, []);
    assert.deepEqual(errors, []);
  });
});

test('the desktop version badge shows release notes and copies without running an update', async () => {
  await withReview({ 'notes.md': '# Release fixture\n' }, [], async (browser, url) => {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    const writes = [];
    page.on('request', request => { if (request.method() !== 'GET') writes.push(new URL(request.url()).pathname); });
    await page.addInitScript(() => {
      Object.defineProperty(navigator, 'clipboard', { value: { writeText: async text => { window.__copied = text; } } });
    });
    await page.route('**/api/version', route => route.fulfill({ json: { current: '1.0', latest: '2.0', updateAvailable: true,
      releases: [{ version: '2.0', notes: 'Example notes <strong>remain text</strong>' }] } }));
    await page.goto(url.href);
    await page.getByText('v1.0 — update available (v2.0)', { exact: true }).click();
    await page.getByRole('heading', { name: 'What’s new since v1.0' }).waitFor();
    await page.getByText('Example notes <strong>remain text</strong>', { exact: true }).waitFor();
    await page.getByRole('button', { name: /Copy.*discuss update/ }).click();
    await page.getByRole('button', { name: 'Copied ✓' }).waitFor();
    assert.equal(await page.evaluate(() => window.__copied), 'discuss update -y');
    assert.deepEqual(writes, []);
  });
});

test('a voice note uploads to the local review and keeps its transcript and playback reference', async () => {
  const transcript = 'Spoken feedback from the test transcription command';
  const command = [process.execPath, '-e', `process.stdout.write(${JSON.stringify(transcript)})`];
  await withReview({ 'notes.md': '# Voice note fixture\n\nA block to review.\n' }, [], async (browser, url) => {
    const page = await browser.newPage();
    await page.addInitScript(fakeVoiceRecorder);
    await page.goto(url.href);
    await page.locator('#doc-content p').hover();
    await page.keyboard.down('v');
    await page.getByText('Recording… release to save; Escape to cancel').waitFor();
    await page.waitForTimeout(410);
    await page.keyboard.up('v');
    await page.getByText(transcript, { exact: true }).waitFor();
    const state = await (await fetch(new URL('/api/state', url))).json();
    const [thread] = state.threads;
    assert.equal(thread.text, transcript);
    assert.deepEqual([thread.anchorStart, thread.anchorEnd], [2, 2]);
    const src = await page.locator('audio[aria-label="Voice note"]').getAttribute('src');
    assert.equal(src, `/api/audio/${thread.audioId}`);
    const audio = await fetch(new URL(src, url));
    assert.equal(audio.headers.get('content-type'), 'audio/webm');
    assert.equal(await audio.text(), 'voice');
  }, `transcription_command = ${JSON.stringify(command)}\n`);
});

test('Markdown review at phone and desktop widths: files, anchored comment, take and verdict', async () => {
  const wide = 'const long_value = '.padEnd(260, 'a');
  const table = `| ${'ExampleColumn | '.repeat(10)}\n| ${'--- | '.repeat(10)}\n| ${'LongUndividedValue | '.repeat(10)}`;
  const notes = `# First file\n\nRollout checks and notes.\n\n\`\`\`javascript\n${wide}\n\`\`\`\n\n${table}\n`;
  await withReview({ 'notes.md': notes, 'checklist.md': '# Release checklist\n\nCheck the installed binary.\n' },
    ['--verdict-options', 'accept:Accept:positive|revise:Request changes:negative!'], async (browser, url) => {
      for (const width of [320, 390, 768, 1440]) {
        const context = await browser.newContext({ viewport: { width, height: 800 }, hasTouch: width < 768, isMobile: width < 768 });
        try {
          const page = await context.newPage();
          await page.goto(url.href);
          await page.getByRole('heading', { name: 'First file' }).waitFor();
          await page.getByRole('button', { name: width < 1024 ? 'Done' : 'Finish review…', exact: true }).waitFor();
          assert.deepEqual(await page.evaluate(() => {
            const isLocalOverflow = selector => {
              const content = document.querySelector(selector);
              return content.scrollWidth > content.clientWidth;
            };
            return [innerWidth, document.documentElement.scrollWidth, isLocalOverflow('#doc-content pre'), isLocalOverflow('#doc-content .table-wrap')];
          }), [width, width, true, true]);
          if (width === 1440) {
            await page.getByRole('button', { name: 'Comment on line 1 in block 3' }).press('Enter');
            const input = page.getByRole('textbox', { name: 'New comment' });
            await input.waitFor();
            assert.equal(await input.evaluate(element => document.activeElement === element), true);
            await input.press('Escape');
          }
        } finally { await context.close(); }
      }
      const phone = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
      const second = await browser.newContext({ viewport: { width: 1440, height: 900 } });
      const page = await phone.newPage();
      const peer = await second.newPage();
      page.setDefaultTimeout(6000);
      peer.setDefaultTimeout(6000);
      await Promise.all([page.goto(url.href), peer.goto(url.href)]);
      const files = page.getByRole('button', { name: 'Files', exact: true });
      await files.click();
      await page.getByRole('button', { name: 'Close Files' }).waitFor();
      await page.keyboard.press('Escape');
      await page.getByRole('button', { name: 'Close Files' }).waitFor({ state: 'hidden' });
      assert.equal(await files.evaluate(button => document.activeElement === button), true);
      await files.click();
      await page.getByRole('button', { name: 'checklist.md' }).last().click();
      await page.getByRole('heading', { name: 'Release checklist' }).waitFor();
      await page.getByRole('button', { name: 'Comment on block 2' }).tap();
      const composer = page.getByRole('textbox', { name: 'New comment' });
      await composer.fill('\n  ');
      assert.equal(await composer.inputValue(), '\n  ');
      await composer.fill('Does the installed build work offline?');
      const draftText = await composer.inputValue();
      await files.click();
      await page.getByRole('button', { name: 'Close Files' }).click();
      await page.waitForFunction(() => document.activeElement?.id === 'review-compose-text');
      await page.setViewportSize({ width: 844, height: 390 });
      assert.equal(await composer.inputValue(), draftText);
      const post = page.getByRole('button', { name: 'Post comment' });
      assert.equal(await post.evaluate(button => button.getBoundingClientRect().bottom <= visualViewport.height + visualViewport.offsetTop), true);
      await page.setViewportSize({ width: 390, height: 844 });
      await page.route(new URL('/api/threads', url).href, route => route.fulfill({ status: 409,
        contentType: 'application/json', body: '{"error":{"message":"Please retry the comment."}}' }), { times: 1 });
      await post.click();
      const error = page.getByRole('alert').filter({ hasText: 'Please retry the comment.' });
      await error.waitFor();
      assert.equal(await composer.inputValue(), draftText);
      await error.getByRole('button', { name: 'Retry' }).click();
      await page.getByText(draftText, { exact: true }).waitFor();
      const state = await (await fetch(new URL('/api/state', url))).json();
      const thread = state.threads.find(item => item.text === draftText);
      assert.ok(thread);
      assert.equal(thread.fileId, state.files.find(file => file.path.endsWith('checklist.md')).id);
      assert.equal(thread.anchorStart, 2);
      await peer.getByRole('button', { name: /checklist\.md/ }).click();
      await peer.getByRole('button', { name: /#2 Check the installed binary/ }).click();
      await peer.getByText(draftText, { exact: true }).waitFor();
      const take = await fetch(new URL(`/api/threads/${thread.id}/takes`, url), {
        method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ text: 'Yes, it works offline.' }),
      });
      assert.equal(take.status, 200);
      await Promise.all([page, peer].map(tab => tab.getByText('Yes, it works offline.', { exact: true }).waitFor()));
      await page.getByRole('button', { name: 'Close Threads' }).click();
      await page.getByRole('button', { name: 'Done', exact: true }).click();
      await page.getByRole('button', { name: 'Request changes' }).click();
      await page.getByRole('alert').filter({ hasText: 'Feedback is required' }).waitFor();
      await page.getByRole('textbox', { name: /Feedback/ }).fill('Record the offline test command.');
      const submission = page.waitForResponse(response => new URL(response.url()).pathname === '/api/done');
      await page.getByRole('button', { name: 'Request changes' }).click();
      assert.equal((await submission).status(), 200);
      // Only the relay sends the terminal close code to peer browsers.
      await page.getByText('Review complete', { exact: true }).waitFor();
    });
});

test('diff review separates the explicit file action from a line comment', async () => {
  const diff = `diff --git a/src/count.rs b/src/count.rs\n--- a/src/count.rs\n+++ b/src/count.rs\n@@ -1 +1,2 @@\n-fn old() {}\n+fn new() {}\n+// ${'wide'.repeat(75)}\n`;
  await withReview({ 'count.diff': diff }, [], async (browser, url) => {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    page.setDefaultTimeout(8000);
    await page.goto(url.href);
    const heading = page.getByRole('heading', { name: /src\/count\.rs/ });
    const newComment = page.getByRole('textbox', { name: 'New comment' });
    await heading.locator('code').click();
    assert.equal(await newComment.count(), 0);
    await heading.getByRole('button', { name: /Start a thread on src\/count\.rs itself/ }).click();
    await newComment.fill('Whole-file comment');
    await page.getByRole('button', { name: 'Post comment' }).click();
    await page.getByText('Whole-file comment', { exact: true }).waitFor();
    await page.setViewportSize({ width: 390, height: 844 });
    await page.getByRole('button', { name: 'Close Threads' }).click();
    const pre = page.locator('#doc-content .review-diff-hunk pre').first();
    assert.equal(await pre.evaluate(element => element.scrollWidth > element.clientWidth), true);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 390);
    await pre.getByRole('button', { name: /Comment on line 2 in block/ }).press('Enter');
    await newComment.fill('Specific line');
    await page.getByRole('button', { name: 'Post comment' }).click();
    await page.getByText('Specific line', { exact: true }).waitFor();
    const state = await (await fetch(new URL('/api/state', url))).json();
    const whole = state.threads.find(thread => thread.text === 'Whole-file comment');
    const line = state.threads.find(thread => thread.text === 'Specific line');
    assert.equal(whole.anchorStart, 1);
    assert.equal(whole.lineRange, undefined);
    assert.ok(line.anchorStart > whole.anchorStart);
    assert.deepEqual(line.lineRange, { start: 2, end: 2 });
  });
});

test('image point and keyboard region keep basis-point coordinates across viewport changes', async () => {
  const png = await readFile(new URL('../../assets/demo/mockup.png', import.meta.url));
  await withReview({ 'mockup.png': png }, [], async (browser, url) => {
    const context = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
    const page = await context.newPage();
    await page.goto(url.href);
    const image = page.getByRole('img', { name: /Click to comment on a point/ });
    await image.evaluate(img => img.decode());
    assert.match(await image.getAttribute('src'), /\/api\/files\/f-1\/raw\?v=/);
    await page.getByRole('button', { name: 'Choose a point on the image' }).tap();
    const size = await image.boundingBox();
    await image.tap({ position: { x: size.width / 4, y: size.height / 4 } });
    const composer = page.getByRole('textbox', { name: 'New comment' });
    await composer.fill('Point on the preview');
    await page.getByRole('button', { name: 'Post comment' }).click();
    await page.getByText('Point on the preview', { exact: true }).waitFor();
    const readThreads = async () => (await (await fetch(new URL('/api/state', url))).json()).threads;
    const pin = (await readThreads()).find(thread => thread.text === 'Point on the preview');
    assert.equal(pin.anchorStart, 1);
    assert.ok(Math.abs(pin.imageAnchor.xPct - 2500) < 45);
    assert.ok(Math.abs(pin.imageAnchor.yPct - 2500) < 70);
    await page.getByRole('button', { name: 'Close Threads' }).click();
    const trigger = await page.getByRole('button', { name: 'Threads', exact: true }).elementHandle();
    await page.waitForFunction(button => button === document.activeElement, trigger);
    await page.setViewportSize({ width: 1440, height: 900 });
    await image.press('r');
    await page.getByText('Arrow keys move the start point.', { exact: false }).waitFor();
    await image.press('Enter');
    await image.press('ArrowRight');
    await image.press('ArrowDown');
    await image.press('Enter');
    await composer.fill('Region on the preview');
    await page.getByRole('button', { name: 'Post comment' }).click();
    await page.getByText('Region on the preview', { exact: true }).waitFor();
    const threads = await readThreads();
    assert.deepEqual(threads.find(thread => thread.id === pin.id).imageAnchor, pin.imageAnchor);
    const region = threads.find(thread => thread.text === 'Region on the preview');
    assert.equal(region.anchorStart, 2);
    assert.deepEqual(region.imageAnchor, { xPct: 5000, yPct: 5000, xEndPct: 5100, yEndPct: 5100 });
    await context.close();
  });
});

test('prototype keeps its sandbox, preserves a draft on reload and resolves element anchors', async () => {
  const first = '<!doctype html><button id="save">Save prototype</button>';
  await withReview({ 'prototype.html': first }, [], async (browser, url, temporary) => {
    const page = await browser.newPage({ viewport: { width: 390, height: 844 } });
    page.setDefaultTimeout(8000);
    await page.goto(url.href);
    const frame = page.frameLocator('iframe.prototype-frame');
    assert.equal(await page.locator('iframe.prototype-frame').getAttribute('sandbox'), 'allow-scripts allow-same-origin');
    await page.getByRole('button', { name: 'Inspect', exact: true }).click();
    await frame.getByRole('button', { name: 'Save prototype' }).click();
    const input = page.getByRole('textbox', { name: 'New comment' });
    await input.fill('Check the reloaded element.');
    const change = async html => fetch(new URL('/api/source', url), {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ fileId: 'f-1', html }),
    });
    assert.equal((await change('<!doctype html><h1>Updated prototype</h1><button id="save">Save prototype</button>')).status, 200);
    await frame.getByRole('heading', { name: 'Updated prototype' }).waitFor();
    assert.equal(await input.inputValue(), 'Check the reloaded element.');
    await page.getByRole('button', { name: 'Post comment' }).click();
    await page.getByText('Check the reloaded element.', { exact: true }).waitFor();
    const getThread = async () => (await (await fetch(new URL('/api/state', url))).json()).threads[0];
    const thread = await getThread();
    assert.deepEqual([thread.anchorStart, thread.anchorEnd], [0, 0]);
    assert.equal(thread.elementAnchor.selector, '#save');
    await page.getByRole('button', { name: 'Close Threads' }).click();
    const resolving = page.waitForResponse(response => new URL(response.url()).pathname === '/api/anchors/resolve'
      && response.request().postDataJSON()?.detachedThreadIds?.includes(thread.id));
    assert.equal((await change('<!doctype html><h1>No button here</h1>')).status, 200);
    await frame.getByRole('heading', { name: 'No button here' }).waitFor();
    assert.equal((await resolving).status(), 200);
    assert.equal((await getThread()).orphaned, true);
    const reattaching = page.waitForResponse(response => new URL(response.url()).pathname === '/api/anchors/resolve'
      && response.request().postDataJSON()?.sourceVersion === 3
      && response.request().postDataJSON()?.detachedThreadIds?.length === 0);
    assert.equal((await change(first)).status, 200);
    await frame.getByRole('button', { name: 'Save prototype' }).waitFor();
    assert.equal((await reattaching).status(), 200);
    assert.notEqual((await getThread()).orphaned, true);

    const added = path.join(temporary, 'added.html');
    await writeFile(added, '<!doctype html><h1>Added prototype</h1>');
    const file = await fetch(new URL('/api/files', url), { method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ path: added }) });
    assert.equal(file.status, 201);
    await page.getByRole('button', { name: 'Files', exact: true }).click();
    await page.getByRole('button', { name: /added\.html/ }).click();
    await page.frameLocator('iframe[title$="added.html"]').getByRole('heading', { name: 'Added prototype' }).waitFor();
  });
});

test('live preview keeps the proxy sandbox and posts an anchor scoped to its route', async () => {
  const upstream = createServer((request, response) => {
    const page = request.url.startsWith('/details')
      ? '<button id="inspect-target">Review this action</button><a href="/start">Back to start</a>'
      : '<h1>Start page</h1><a href="/details?tab=live">Open details</a>';
    response.writeHead(200, { 'content-type': 'text/html; charset=utf-8' }).end(`<!doctype html>${page}`);
  });
  upstream.listen(0, '127.0.0.1');
  await once(upstream, 'listening');
  try {
    await withReview({}, [`http://127.0.0.1:${upstream.address().port}/start`], async (browser, url) => {
      const page = await browser.newPage({ viewport: { width: 390, height: 844 } });
      page.setDefaultTimeout(8000);
      await page.goto(url.href);
      const frame = page.frameLocator('iframe.prototype-frame');
      assert.equal(await page.locator('iframe.prototype-frame').getAttribute('sandbox'),
        'allow-scripts allow-same-origin allow-forms allow-modals allow-popups allow-popups-to-escape-sandbox allow-downloads');
      await page.getByRole('button', { name: 'Interact', exact: true }).click();
      await frame.getByRole('link', { name: 'Open details' }).click();
      await page.getByText('/details?tab=live', { exact: true }).waitFor();
      await page.getByRole('button', { name: 'Inspect', exact: true }).click();
      await frame.getByRole('button', { name: 'Review this action' }).click();
      await page.getByRole('textbox', { name: 'New comment' }).fill('This action needs a label.');
      await page.getByRole('button', { name: 'Post comment' }).click();
      await page.getByText('This action needs a label.', { exact: true }).waitFor();
      const state = await (await fetch(new URL('/api/state', url))).json();
      assert.equal(state.threads[0].elementAnchor.route, '/details?tab=live');
      assert.equal(state.threads[0].elementAnchor.selector, '#inspect-target');
      await page.getByRole('button', { name: 'Close Threads' }).click();
      await page.getByRole('button', { name: 'Interact', exact: true }).click();
      await frame.getByRole('link', { name: 'Back to start' }).click();
      await frame.getByRole('heading', { name: 'Start page' }).waitFor();
      assert.equal((await (await fetch(new URL('/api/state', url))).json()).threads[0].orphaned, undefined);
    });
  } finally {
    await new Promise((resolve, reject) => upstream.close(error => error ? reject(error) : resolve()));
  }
});

test('phone block editing has touch actions and retains a draft if the block disappears', async () => {
  await withReview({ 'notes.md': '# Notes\n\nEditable block.\n' }, [], async (browser, url) => {
    const page = await browser.newPage({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
    const send = (route, method, body) => fetch(new URL(route, url), {
      method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
    });
    await page.goto(url.href);
    await page.getByRole('button', { name: 'Edit', exact: true }).tap();
    const edit = page.getByRole('button', { name: 'Edit block 2' });
    const editor = page.getByRole('textbox', { name: 'Edit block markdown' });
    await page.route('**/api/blocks/2?*', route => route.abort('failed'), { times: 1 });
    await edit.tap();
    await page.getByRole('button', { name: 'Retry loading block' }).tap();
    assert.match(await editor.inputValue(), /Editable block/);
    await editor.fill('Discard this text.');
    await page.getByRole('button', { name: 'Cancel edit' }).tap();
    await editor.waitFor({ state: 'hidden' });
    await edit.tap();
    assert.match(await editor.inputValue(), /Editable block/);
    await editor.fill('Saved using touch.');
    await page.getByRole('button', { name: 'Save block' }).tap();
    await page.locator('#doc-content p').getByText('Saved using touch.').waitFor();
    await edit.tap();
    await editor.fill('Keep this unsaved draft.');
    assert.equal((await send('/api/proposals/hold', 'PUT', { hold: false })).status, 200);
    assert.equal((await send('/api/source', 'POST', { fileId: 'f-1', markdown: '# Notes\n', threadAnchors: [] })).status, 200);
    const fallback = page.getByRole('textbox', { name: 'Unsaved block markdown' });
    await fallback.waitFor();
    assert.equal(await fallback.inputValue(), 'Keep this unsaved draft.');
    await page.getByText('The block you were editing is gone.', { exact: false }).waitFor();
  });
});

test('local preview saves an inline block and applies a held proposal', async () => {
  await withReview({ 'changes.md': '# Review\n\nOriginal block.\n' }, [], async (browser, url) => {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    page.setDefaultTimeout(8000);
    await page.goto(url.href);
    const edit = page.getByRole('button', { name: 'Edit', exact: true });
    await edit.click();
    await page.getByRole('button', { name: 'Edit block 2' }).focus();
    await page.keyboard.press('Enter');
    const editor = page.getByRole('textbox', { name: 'Edit block markdown' });
    await editor.waitFor();
    assert.match(await editor.inputValue(), /Original block/);
    await editor.fill('Edited block.');
    const save = page.waitForResponse(response => new URL(response.url()).pathname === '/api/blocks/2'
      && response.request().method() === 'PATCH');
    await editor.press('Control+Enter');
    assert.equal((await save).status(), 200);
    const doc = page.locator('#doc-content');
    await editor.waitFor({ state: 'hidden' });
    await doc.locator('p').filter({ hasText: 'Edited block.' }).waitFor();
    await edit.click();

    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    const hold = page.getByRole('button', { name: /Review changes before applying/ });
    for (const expected of ['false', 'true']) {
      const setting = page.waitForResponse(response => new URL(response.url()).pathname === '/api/proposals/hold');
      await hold.click();
      assert.equal((await setting).status(), 200);
      assert.equal(await hold.getAttribute('aria-pressed'), expected);
    }
    await page.getByRole('button', { name: 'Close settings' }).click();
    const suggestion = await fetch(new URL('/api/source', url), {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({
        fileId: 'f-1', markdown: '# Review\n\n**Proposed** block.\n', threadAnchors: [],
      }),
    });
    assert.equal(suggestion.status, 202, `push was not held for review: ${await suggestion.text()}`);
    const proposal = page.getByRole('region', { name: 'Suggested document change' });
    await proposal.waitFor();
    await doc.locator('p').filter({ hasText: 'Edited block.' }).waitFor();
    await proposal.getByRole('button', { name: '1 change' }).click();
    const card = doc.locator('.review-proposal-old + .review-proposal-card');
    await card.locator('strong').getByText('Proposed', { exact: true }).waitFor();
    assert.equal(await card.locator('[data-anchor-idx]').count(), 0);
    const skip = card.getByRole('button', { name: 'Skip', exact: true });
    await skip.click();
    assert.equal(await skip.getAttribute('aria-pressed'), 'true');
    assert.equal(await skip.evaluate(button => button === document.activeElement), true);
    assert.equal(await proposal.getByRole('button', { name: /Update document/ }).isDisabled(), true);
    await card.getByRole('button', { name: 'Use', exact: true }).click();
    await proposal.getByRole('button', { name: 'Update document', exact: true }).click();
    await doc.locator('p[data-anchor-idx]').filter({ hasText: 'Proposed block.' }).waitFor();
    await proposal.waitFor({ state: 'hidden' });
  });
});
