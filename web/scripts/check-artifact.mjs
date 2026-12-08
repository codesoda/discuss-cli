import assert from 'node:assert/strict';
import { readFile, stat } from 'node:fs/promises';
import { embeddedNotices } from './license-notices.ts';

const artifact = new URL('../../assets/ui/index.html', import.meta.url);
const html = await readFile(artifact, 'utf8');
assert.ok(!html.includes('\r\n'), 'artifact must use the repository LF line endings');
const markers = [
  '<script id="discuss-prefs"></script>',
  '<script id="discuss-initial-state"></script>',
  '<script id="discuss-rendered-files"></script>',
  '<script id="discuss-mermaid-shim"></script>',
  '<section id="doc-content"></section>',
];
for (const marker of markers) {
  assert.equal(html.split(marker).length - 1, 1, `missing or duplicated ${marker}`);
}
const at = (value) => { const i = html.indexOf(value); assert.ok(i >= 0, `missing ${value}`); return i; };
assert.ok(at(markers[0]) < at('id="discuss-theme-bootstrap"'));
assert.ok(at('id="discuss-theme-bootstrap"') < at('<style'));
assert.ok(at(markers[1]) < at(markers[2]));
assert.ok(at(markers[2]) < at(markers[3]));
assert.ok(at(markers[3]) < at(markers[4]));
assert.ok(at(markers[4]) < at('type="module"'), 'module must execute after all seeds');
assert.match(html, /name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover"/);
assert.doesNotMatch(html, /localStorage|user-scalable=no|maximum-scale=1/);
assert.doesNotMatch(html, /<(?:script|link)\b[^>]*(?:src|href)="(?:https?:|\/)/i);
assert.doesNotMatch(html, /<link\s+[^>]*rel="stylesheet"/i);
assert.match(html, /<title>Discuss review<\/title>/);
assert.equal(html.split('<script type="module"').length - 1, 1, 'expected exactly one bundled module');
const notices = embeddedNotices();
for (const notice of notices) {
  assert.ok(html.includes(notice), `served artifact is missing notice: ${notice.split('\n', 1)[0]}`);
}
console.log(`Artifact contract valid: ${((await stat(artifact)).size / 1024).toFixed(1)} KiB, 5 injection markers, ${notices.length} full notices`);
