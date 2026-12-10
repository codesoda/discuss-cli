import { readdirSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';

/** Preserve notice text except for the repository's LF line endings. */
export function noticeBlock(label: string, text: string, kind: 'html' | 'javascript'): string {
  const [open, close] = kind === 'html' ? ['<!--', '-->'] : ['/*!', '*/'];
  const normalized = text.replaceAll('\r\n', '\n');
  if (normalized.includes(close)) throw new Error(`Unsafe ${kind} comment in ${label}`);
  return `${open} ${label}\n${normalized}\n${close}`;
}

/** Keep license text in the served artifact, including when released as a lone binary. */
export function embeddedNotices(): string[] {
  const web = resolve(import.meta.dirname, '..');
  const lock = JSON.parse(readFileSync(resolve(web, 'package-lock.json'), 'utf8')) as {
    packages: Record<string, { dev?: boolean; version?: string }>;
  };
  function format(label: string, filename: string) {
    return noticeBlock(label, readFileSync(resolve(web, filename), 'utf8'), 'html');
  }

  const notices = ['LICENSE.siteplane-ui', 'TRADEMARKS.siteplane-ui.md'].map(name => format(name, name));
  for (const location of Object.keys(lock.packages).sort()) {
    const entry = lock.packages[location];
    // Tailwind's generated CSS is the one build-only package we distribute.
    if (!location || (entry.dev && location !== 'node_modules/tailwindcss')) continue;
    const name = location.split('node_modules/').at(-1);
    const files = readdirSync(resolve(web, location)).filter(file => /^(licen[cs]e|notice)([._-]|$)/i.test(file)).sort();
    if (!files.length) throw new Error(`No license notice found in ${location}`);
    for (const file of files) notices.push(format(`${name}@${entry.version} ${file}`, `${location}/${file}`));
  }
  return notices;
}
