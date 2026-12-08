import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const web = fileURLToPath(new URL('../', import.meta.url));
const artifact = new URL('../../assets/ui/index.html', import.meta.url);
const run = () => {
  const result = spawnSync('npm', ['run', 'build'], { cwd: web, stdio: 'inherit' });
  if (result.status !== 0) throw new Error(`build failed: ${result.status}`);
};
const bundled = await readFile(artifact);
run();
const first = await readFile(artifact);
assert.ok(first.equals(bundled), 'checked-in UI differs from a clean build; rebuild and commit assets/ui/index.html');
run();
assert.ok((await readFile(artifact)).equals(first), 'two successive builds produced different HTML');
console.log('Both builds match the checked-in UI artifact byte for byte');
