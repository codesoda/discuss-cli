import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const web = fileURLToPath(new URL('../', import.meta.url));
const artifacts = ['assets/ui/index.html', 'assets/mermaid.min.js'];
const readArtifacts = () => Promise.all(artifacts.map(path => readFile(new URL(`../../${path}`, import.meta.url))));
const run = () => {
  const result = spawnSync('npm', ['run', 'build'], { cwd: web, stdio: 'inherit' });
  if (result.status !== 0) throw new Error(`build failed: ${result.status}`);
};
const bundled = await readArtifacts();
run();
const first = await readArtifacts();
for (const [i, artifact] of artifacts.entries()) {
  assert.ok(first[i].equals(bundled[i]), `${artifact} differs from a clean build; rebuild and commit it`);
}
run();
const second = await readArtifacts();
for (const [i, artifact] of artifacts.entries()) {
  assert.ok(second[i].equals(first[i]), `two successive builds produced different ${artifact}`);
}
console.log('Both builds match the checked-in HTML and Mermaid assets byte for byte');
