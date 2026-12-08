// Explicit, development-only registry snapshot. Never runs during build or at runtime.
import { createHash } from 'node:crypto';
import { mkdir, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const root = fileURLToPath(new URL('../', import.meta.url));
const roots = ['button', 'sheet', 'dropdown-menu', 'dialog'];
const names = [];
const visited = new Set();
const registry = 'https://ui.siteplane.io/registry/v/2.1.0/';
const sha256 = (value) => createHash('sha256').update(value).digest('hex');
const files = {};
const items = {};
async function install(name) {
  if (visited.has(name)) return;
  visited.add(name);
  const url = `${registry}${name}.json`;
  const response = await fetch(url);
  if (!response.ok) throw new Error(`${url}: ${response.status}`);
  const raw = await response.text();
  const item = JSON.parse(raw);
  if (item.name !== name) throw new Error(`Unexpected registry item ${item.name}`);
  for (const dependency of item.registryDependencies ?? []) {
    if (!dependency.startsWith(registry) || !dependency.endsWith('.json')) throw new Error(`Unpinned registry dependency ${dependency}`);
    await install(dependency.slice(registry.length, -'.json'.length));
  }
  names.push(name);
  items[name] = { url, sha256: sha256(raw), dependencies: item.dependencies ?? [], registryDependencies: item.registryDependencies ?? [] };
  for (const file of item.files) {
    if (!file.target.startsWith('~/') || file.target.includes('..')) throw new Error(`Unsafe target ${file.target}`);
    const target = file.target.slice(2);
    if (files[target] && files[target] !== sha256(file.content)) throw new Error(`Conflicting target ${target}`);
    files[target] = sha256(file.content);
    const dest = path.join(root, target);
    await mkdir(path.dirname(dest), { recursive: true });
    await writeFile(dest, file.content);
  }
}
for (const name of roots) await install(name);
await writeFile(path.join(root, 'siteplane-lock.json'), JSON.stringify({ version: '2.1.0', items, files }, null, 2) + '\n');
console.log(`Installed ${names.length} Siteplane registry items, ${Object.keys(files).length} source files`);
