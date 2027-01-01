// Writes the clickable preview of the client as one HTML file:
//
//   npm run preview:page [-- OUT.html]
//
// See "The clickable preview" in README.md.

import { writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { buildPreview, commitName } from '../preview/build.ts';

// A preview is the app as it ships, whatever this runs in.
process.env.NODE_ENV = 'production';

const out = resolve(process.argv[2] ?? 'preview.html');
const html = await buildPreview(commitName());
writeFileSync(out, html);
console.log(`${out} (${(Buffer.byteLength(html) / 1024 / 1024).toFixed(1)} MB)`);
