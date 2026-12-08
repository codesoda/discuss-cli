import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile, readdir } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const root = fileURLToPath(new URL('../', import.meta.url));
const lock = JSON.parse(await readFile(path.join(root, 'siteplane-lock.json'), 'utf8'));
assert.equal(lock.version, '2.1.0');
for (const name of ['button', 'sheet', 'dropdown-menu']) {
  assert.ok(Object.hasOwn(lock.items, name), `missing ${name}`);
}
const hash = (value) => createHash('sha256').update(value).digest('hex');
for (const [name, item] of Object.entries(lock.items)) {
  assert.equal(item.url, `https://ui.siteplane.io/registry/v/2.1.0/${name}.json`);
  assert.match(item.sha256, /^[a-f0-9]{64}$/);
  for (const dependency of item.registryDependencies) {
    assert.ok(Object.values(lock.items).some((other) => other.url === dependency), `missing ${dependency}`);
  }
  const manifest = JSON.parse(await readFile(path.join(root, 'package.json'), 'utf8'));
  for (const dependency of item.dependencies) {
    const separator = dependency.lastIndexOf('@');
    assert.equal(manifest.dependencies[dependency.slice(0, separator)], dependency.slice(separator + 1), `missing ${dependency}`);
  }
}
for (const [name, expected] of Object.entries(lock.files)) {
  assert.equal(hash(await readFile(path.join(root, name))), expected, `modified ${name}`);
}
async function list(dir) {
  const names = [];
  for (const entry of await readdir(path.join(root, dir), { withFileTypes: true })) {
    const name = path.posix.join(dir, entry.name);
    names.push(...(entry.isDirectory() ? await list(name) : [name]));
  }
  return names;
}
assert.deepEqual((await list('src/siteplane')).sort(), Object.keys(lock.files).filter((name) => name.startsWith('src/siteplane/')).sort(), 'untracked Siteplane source');
console.log(`Siteplane ${lock.version}: ${Object.keys(lock.items).length} registry items and ${Object.keys(lock.files).length} files verified`);
