import { readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';
import { viteSingleFile } from 'vite-plugin-singlefile';
import { bundledPrismGrammars } from './scripts/prism-grammars.ts';
import { embeddedNotices } from './scripts/license-notices.ts';

const notices = embeddedNotices().join('\n');

export default defineConfig({
  base: './',
  // Emit literal whitespace inside grammar strings as escapes. Some Prism
  // grammars have spaces and tabs in one pattern; do not let a minifier turn
  // those significant characters into indentation in the generated HTML.
  esbuild: { supported: { 'template-literal': false } },
  plugins: [react(), tailwindcss(), bundledPrismGrammars(), viteSingleFile(), {
    name: 'discuss-embedded-artifact',
    enforce: 'post',
    transformIndexHtml: { order: 'post', handler: (html) => html.replace('</body>', () => `${notices}\n</body>`) },
    closeBundle() {
      // Vite hoists inline modules into <head>. Keep the served module physically
      // after all server-owned seeds so the injection boundary is unambiguous.
      const output = resolve(import.meta.dirname, '../assets/ui/index.html');
      const html = readFileSync(output, 'utf8');
      const modules = [...html.matchAll(/^[\t ]*(<script type="module"[^>]*>[\s\S]*?<\/script>)\n/gm)];
      if (modules.length !== 1 || !html.includes('<div id="root"></div>')) throw new Error('Unexpected Vite module output');
      // Bundle source can contain $&, $' and $` in grammar definitions. A
      // replacement function keeps those bytes literal during relocation.
      writeFileSync(output, html.replace(modules[0][0], '')
        .replace('<div id="root"></div>', () => `<div id="root"></div>\n    ${modules[0][1]}`));
    },
  }],
  build: {
    outDir: resolve(import.meta.dirname, '../assets/ui'),
    emptyOutDir: false,
    assetsInlineLimit: 100000000,
    cssCodeSplit: false,
  },
});
