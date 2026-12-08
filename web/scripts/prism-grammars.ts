import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import type { Plugin } from 'vite';

interface Language {
  alias?: string | string[];
}

// The legacy CDN autoloader used this same package's grammar inventory.
// Compile functions, not source strings to evaluate in the browser. Each
// function runs only when its language or one of its dependencies is needed.
export function bundledPrismGrammars(): Plugin {
  const virtualId = 'virtual:discuss-prism-grammars';
  const resolved = `\0${virtualId}`;
  return {
    name: 'discuss-prism-grammars',
    resolveId(id) { if (id === virtualId) return resolved; },
    load(id) {
      if (id !== resolved) return;
      const require = createRequire(import.meta.url);
      const manifest = require('prismjs/components.json') as { languages: Record<string, Language | string> };
      const getLoader = require('prismjs/dependencies.js') as (
        source: typeof manifest, ids: string[], loaded: string[],
      ) => { load: (part: (language: string) => void) => void };
      const definitions: string[] = [];
      const aliases: Record<string, string> = {};
      const order: Record<string, string[]> = {};
      for (const [language, entry] of Object.entries(manifest.languages)) {
        if (language === 'meta') continue;
        const filename = require.resolve(`prismjs/components/prism-${language}.min.js`);
        definitions.push(`${JSON.stringify(language)}: function(Prism) {\n${readFileSync(filename, 'utf8')}\n}`);
        if (typeof entry !== 'string' && entry.alias) {
          for (const alias of [entry.alias].flat()) aliases[alias] = language;
        }
        const dependencies: string[] = [];
        getLoader(manifest, [language], ['core']).load(part => dependencies.push(part));
        order[language] = dependencies;
      }
      return [
        `export const aliases = ${JSON.stringify(aliases)};`,
        `export const grammarOrder = ${JSON.stringify(order)};`,
        `export const grammars = {${definitions.join(',\n')}};`,
      ].join('\n');
    },
  };
}
