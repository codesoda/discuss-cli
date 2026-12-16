// DISCUSS_SHARED_BROWSER=1 cargo test --test relay shared_browser_pr -- --nocapture
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { launchBrowser } from './fixtures/launch-browser.mjs';

const { SHARED_LOCAL_URL: local, SHARED_VIEWER_URL: viewer, SHARED_THREAD_ID: imported } = process.env;
assert.ok(local && viewer && imported, 'run through the Rust PR relay fixture');
assert.equal(new URL(local).hostname, '127.0.0.1');
assert.match(new URL(viewer).hostname, /^[a-z0-9]+\.localhost$/);
const card = (page, id) => page.locator(`.review-thread[data-thread-id="${id}"]`);
const viewed = page => page.getByRole('checkbox', { name: 'Mark src/lib.rs as viewed' });

async function expandThread(page, id) {
  const heading = card(page, id).locator('.review-thread-heading');
  if (await heading.getAttribute('aria-expanded') === 'false') await heading.click();
}

async function openReview(browser, origin, errors) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  await context.route('**/*', route => {
    const url = new URL(route.request().url());
    // Even the host must not trigger a release lookup or request a CDN asset.
    return url.origin === origin && url.pathname !== '/api/version' ? route.continue() : route.abort();
  });
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  page.on('pageerror', error => errors.push(error.message));
  const sync = page.waitForResponse(response => response.url() === `${origin}/api/state` && response.ok());
  assert.equal((await page.goto(origin)).status(), 200);
  const snapshot = await (await sync).json();
  assert.equal(snapshot.prSession.phase, 'reviewing');
  assert.equal(snapshot.prSession.pr.headSha, 'b'.repeat(40));
  await page.getByRole('link', { name: 'Files on GitHub' }).waitFor();
  await page.locator('.review-tree button[aria-label*="src/lib.rs"]').click();
  await expandThread(page, imported);
  await card(page, imported).locator('.review-thread-body').getByText('Imported question', { exact: true }).waitFor();
  assert.equal(await viewed(page).isChecked(), false);
  return page;
}

async function reply(from, to, text) {
  const thread = card(from, imported);
  await thread.getByRole('textbox').fill(text);
  await thread.getByRole('button', { name: 'Save', exact: true }).click();
  await card(to, imported).locator('.review-message').getByText(text, { exact: true }).waitFor();
  await to.waitForFunction(id => document.querySelector(`[data-thread-id="${id}"] textarea`)?.value === '', imported);
}

async function postThread(from, to, text) {
  await from.getByRole('textbox', { name: 'New comment' }).fill(text);
  const created = from.waitForResponse(response => response.url().endsWith('/api/threads') && response.ok());
  await from.getByRole('button', { name: 'Post comment' }).click();
  const thread = await (await created).json();
  await expandThread(to, thread.id);
  await card(to, thread.id).locator('.review-thread-body').getByText(text, { exact: true }).waitFor();
  const state = await to.evaluate(async () => (await fetch('/api/state')).json());
  return state.threads.find(item => item.id === thread.id);
}

test('host and remote discuss a pinned PR and the host closes the link with unresolved threads', async () => {
  const browser = await launchBrowser();
  const errors = [];
  try {
    const [host, remote] = await Promise.all([openReview(browser, local, errors), openReview(browser, viewer, errors)]);
    await reply(remote, host, 'Remote answer to the imported question');
    await reply(host, remote, 'Host follow-up on the same question');
    const take = await fetch(`${local}/api/threads/${imported}/takes`, {
      method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ text: 'Agent checked the diff' }),
    });
    assert.equal(take.status, 200);
    await card(remote, imported).getByText('Agent checked the diff', { exact: true }).waitFor();

    await viewed(remote).click();
    await Promise.all([host, remote].map(page =>
      page.getByRole('checkbox', { name: /viewed/, checked: true, disabled: false }).waitFor()));
    await viewed(host).click();
    await remote.getByRole('checkbox', { name: /viewed/, checked: false, disabled: false }).waitFor();
    await remote.getByRole('button', { name: 'Comment on line 1 in block 3' }).press('Enter');
    const inline = await postThread(remote, host, 'Remote inline note');
    assert.equal(inline.lineRange.start, 1);

    // Keep keyboard focus on the file anchor while the other reviewer resolves
    // the inline thread. A locator press here would silently refocus the button.
    const fileAnchor = host.getByRole('button', { name: /Start a thread on .* itself, not a particular line/ });
    await fileAnchor.focus();
    const before = await fileAnchor.boundingBox();
    await expandThread(remote, inline.id);
    await card(remote, inline.id).getByRole('button', { name: 'Resolve', exact: true }).click();
    await card(host, inline.id).getByRole('button', { name: 'Reopen', exact: true }).waitFor();
    assert.deepEqual(await fileAnchor.boundingBox(), before);
    assert.ok(await fileAnchor.evaluate(button => document.activeElement === button));
    await host.keyboard.press('Enter');
    const whole = await postThread(host, remote, 'Host file note');
    assert.equal(whole.anchorStart, 1);
    assert.equal(whole.lineRange ?? null, null);
    assert.equal(whole.fileId, inline.fileId);

    await host.getByRole('button', { name: 'Finish review', exact: true }).click();
    await Promise.all([host, remote].map(page => page.getByText('Review complete', { exact: true }).waitFor()));
    // The fake relay has dropped its publisher request channel, not just disabled the UI.
    assert.equal(await remote.evaluate(async () => (await fetch('/api/state')).status), 503);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
  }
});
