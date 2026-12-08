declare module 'virtual:discuss-prism-grammars' {
  export const aliases: Record<string, string>;
  export const grammarOrder: Record<string, readonly string[]>;
  export const grammars: Record<string, (prism: typeof import('prismjs')) => void>;
}
