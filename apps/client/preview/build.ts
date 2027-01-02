// Builds the preview as one HTML file that loads nothing: the client's own
// main.tsx and styles over the made-up gateway, inside the shell that names
// the commit and offers the example states. Run by scripts/preview-page.mjs.

import { execFileSync } from 'node:child_process';
import { readdirSync, readFileSync } from 'node:fs';
import { extname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import react from '@vitejs/plugin-react';
import { build, type Plugin, type Rollup } from 'vite';

/** The most Mitzo's preview opens. */
export const MAX_BYTES = 5 * 1024 * 1024;

const ROOT = fileURLToPath(new URL('..', import.meta.url));
const HERE = join(ROOT, 'preview');

export interface Commit {
  name: string;
  subject: string;
}

/** This commit, and whether the client has changes that are not in it. */
export function commitName(): Commit {
  const git = (...args: string[]) => execFileSync('git', args, { cwd: ROOT, encoding: 'utf8' }).trim();
  const changed = git('status', '--porcelain', '--', '.') !== '';
  return {
    name: `${git('log', '-1', '--format=%h')}${changed ? ' + changes' : ''}`,
    subject: git('log', '-1', '--format=%s'),
  };
}

/** The client's `react-router-dom`, with the address in memory (router.tsx). */
const routerInMemory: Plugin = {
  name: 'mitzo-preview-router',
  enforce: 'pre',
  resolveId(source, importer) {
    const router = join(HERE, 'router.tsx');
    return source === 'react-router-dom' && importer !== router ? router : null;
  },
};

const TYPES: Record<string, string> = { '.png': 'image/png', '.svg': 'image/svg+xml' };

/** `code` with each file of `public/` that it names by address put in its place. */
function withPublicFiles(code: string): string {
  return readdirSync(join(ROOT, 'public')).reduce((text, name) => {
    const named = new RegExp(`(["'\`(])/${name.replaceAll('.', '\\.')}(?=["'\`)])`, 'g');
    return text.replace(named, (_, before: string) => {
      const type = TYPES[extname(name)];
      if (!type) throw new Error(`The preview can't hold public/${name}: give its type in preview/build.ts`);
      const data = readFileSync(join(ROOT, 'public', name)).toString('base64');
      return `${before}data:${type};base64,${data}`;
    });
  }, code);
}

/** `text` with `from`, which must be there, replaced. */
function replaced(text: string, from: string | RegExp, to: string): string {
  const out = text.replace(from, () => to);
  if (out === text) throw new Error(`The preview can't find ${from} in the page it builds`);
  return out;
}

/**
 * `css` with no safe areas. Mitzo's viewer is already inside the phone's own,
 * and iOS gives them to the page in it a second time.
 */
function withoutSafeAreas(css: string): string {
  const out = css.replace(/env\(\s*safe-area-inset-\w+\s*\)/g, '0px');
  if (out.includes('safe-area-inset')) {
    throw new Error('The preview can’t take every safe area out of the styles: see withoutSafeAreas in preview/build.ts');
  }
  return out;
}

/** The client's page, as its index.html gives it, with its code and styles inside. */
async function clientPage(): Promise<string> {
  const built = await build({
    root: ROOT,
    configFile: false,
    publicDir: false,
    logLevel: 'warn',
    plugins: [routerInMemory, react()],
    build: {
      write: false,
      assetsInlineLimit: Number.MAX_SAFE_INTEGER,
      cssCodeSplit: false,
      modulePreload: false,
      rollupOptions: {
        input: join(HERE, 'page.ts'),
        output: { format: 'iife', inlineDynamicImports: true },
      },
    },
  });
  let code = '';
  let css = '';
  for (const file of (built as Rollup.RollupOutput).output) {
    if (file.type === 'chunk') code += file.code;
    else if (file.fileName.endsWith('.css')) css += String(file.source);
    else throw new Error(`The preview can't hold ${file.fileName}`);
  }
  // Nothing in the code may close its own script element.
  const script = withPublicFiles(code).replace(/<(?=\/script|!--)/gi, '\\x3c');
  let page = readFileSync(join(ROOT, 'index.html'), 'utf8');
  page = replaced(page, /<link rel="icon"[^>]*>/, '');
  page = replaced(page, /<script type="module"[^>]*><\/script>/, `<script>${script}</script>`);
  return replaced(page, '</head>', `<style>${withPublicFiles(withoutSafeAreas(css))}</style></head>`);
}

const escaped = (text: string) =>
  text.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);

/** The whole preview. */
export async function buildPreview(commit: Commit): Promise<string> {
  const page = await clientPage();
  let html = readFileSync(join(HERE, 'shell.html'), 'utf8');
  html = replaced(html, '%COMMIT%', escaped(commit.name));
  html = replaced(html, '%SUBJECT%', escaped(commit.subject));
  html = replaced(html, '%PAGE%', JSON.stringify(page).replaceAll('<', '\\u003c'));
  const bytes = Buffer.byteLength(html);
  if (bytes > MAX_BYTES) {
    throw new Error(`The preview is ${bytes} bytes. Mitzo opens ${MAX_BYTES} at most.`);
  }
  return html;
}
