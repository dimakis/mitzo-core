// @vitest-environment node
// The native shell is swappable: only its adapter may import the wrapper's
// packages. Every other file talks to `NativeBridge` (./bridge.ts).

import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const SRC = fileURLToPath(new URL('..', import.meta.url));

/** Wrapper package scopes, and the one adapter allowed to import each. */
const WRAPPERS: Array<{ scope: string; adapter: string }> = [
  { scope: '@capacitor/', adapter: 'native/capacitor.ts' },
  { scope: '@tauri-apps/', adapter: 'native/tauri.ts' },
];

function sources(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return sources(path);
    return /\.(ts|tsx)$/.test(name) ? [path] : [];
  });
}

/** The module specifiers `text` imports: static, side-effect, dynamic, re-export, require. */
export function importedModules(text: string): string[] {
  const re = /(?:\bfrom\s*|\bimport\s*\(\s*|\bimport\s+|\brequire\s*\(\s*)['"]([^'"]+)['"]/g;
  return [...text.matchAll(re)].map((m) => m[1]);
}

describe('native wrapper imports', () => {
  it('only the adapter imports its wrapper', () => {
    const offenders: string[] = [];
    for (const file of sources(SRC)) {
      const rel = relative(SRC, file).replaceAll('\\', '/');
      // This file's fixtures below are strings, not imports.
      if (rel === 'native/bridge-imports.test.ts') continue;
      for (const mod of importedModules(readFileSync(file, 'utf8'))) {
        for (const w of WRAPPERS) {
          if (mod.startsWith(w.scope) && rel !== w.adapter) offenders.push(`${rel}: ${mod}`);
        }
      }
    }
    expect(offenders).toEqual([]);
  });

  it('the rule sees every form of import', () => {
    const text = [
      "import { App } from '@capacitor/app';",
      'import {',
      '  Capacitor,',
      "} from '@capacitor/core';",
      "import '@capacitor/side-effect';",
      "const m = await import('@capacitor/dynamic');",
      "export { x } from '@capacitor/reexport';",
      "const r = require('@capacitor/required');",
      '// a comment about @capacitor/core is not an import',
    ].join('\n');
    expect(importedModules(text)).toEqual([
      '@capacitor/app',
      '@capacitor/core',
      '@capacitor/side-effect',
      '@capacitor/dynamic',
      '@capacitor/reexport',
      '@capacitor/required',
    ]);
  });
});
