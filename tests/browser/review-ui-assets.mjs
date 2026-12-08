// Run with: cargo build && node --test tests/browser/review-ui-assets.mjs
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { copyFile, mkdtemp, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { test } from 'node:test';
import { launchBrowser } from './fixtures/launch-browser.mjs';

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

async function withReview(documents, flags, run) {
  const temporary = await mkdtemp(path.join(os.tmpdir(), 'discuss-ui-assets-'));
  let browser, child, exited;
  try {
    const name = process.platform === 'win32' ? 'discuss.exe' : 'discuss';
    const binary = path.join(temporary, name);
    await copyFile(process.env.DISCUSS_BIN || path.resolve(import.meta.dirname, '../../target/debug', name), binary);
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
    await run(browser, url);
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
