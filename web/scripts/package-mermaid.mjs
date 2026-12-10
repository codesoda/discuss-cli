import { readFile, writeFile } from 'node:fs/promises';
import { transformWithEsbuild } from 'vite';

// Take the official standalone browser build; the CLI embeds it as a separate asset.
const packageDir = new URL('../node_modules/mermaid/', import.meta.url);
const output = new URL('../../assets/mermaid.min.js', import.meta.url);
const bundle = await readFile(new URL('dist/mermaid.min.js', packageDir), 'utf8');
// Escape significant whitespace inside template strings instead of trimming it.
const { code } = await transformWithEsbuild(bundle, 'mermaid.min.js', {
  minifyWhitespace: true,
  supported: { 'template-literal': false },
  legalComments: 'inline',
});
const { version } = JSON.parse(await readFile(new URL('package.json', packageDir), 'utf8'));
const notices = await Promise.all(['LICENSE', 'THIRD_PARTY_NOTICES'].map(async name => {
  const text = (await readFile(new URL(name, packageDir), 'utf8')).replaceAll('\r\n', '\n').trimEnd();
  if (text.includes('*/')) throw new Error(`Unsafe comment in Mermaid ${name}`);
  return `/*! Mermaid ${version} ${name}\n${text}\n*/`;
}));
await writeFile(output, `${code}\n${notices.join('\n')}\n`);
