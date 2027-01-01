// Made-up data and the preview never reach the app the owner runs: the real
// build fails if anything it is made from is theirs.

import { relative } from 'node:path';
import type { Plugin } from 'vite';

/** The files that only tests, stubs and the preview may use, from the client's folder. */
const MADE_UP = [/^preview\//, /(^|\/)test-fixtures\.[jt]sx?$/, /^src\/data\/work\/stub\.ts$/, /\.test\.[jt]sx?$/];

/** Those of `files` (absolute paths, as a build names its modules) that are made up. */
export function madeUp(root: string, files: Iterable<string>): string[] {
  return [...files]
    .map((f) => relative(root, f.split('?')[0]).replaceAll('\\', '/'))
    .filter((f) => MADE_UP.some((is) => is.test(f)));
}

export function noMadeUpData(): Plugin {
  let root = '';
  return {
    name: 'mitzo-no-made-up-data',
    apply: 'build',
    configResolved(config) {
      root = config.root;
    },
    buildEnd(error) {
      if (error) return;
      const found = madeUp(root, this.getModuleIds());
      if (found.length > 0) {
        this.error(`The app's build would hold made-up data or the preview: ${found.join(', ')}`);
      }
    },
  };
}
