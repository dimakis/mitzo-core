// The work-item service's stub (src/data/work/stub.ts) as a server on
// loopback, for trying the Work tab through a real gateway with no service:
//
//   node --experimental-strip-types scripts/work-stub.mjs [PORT]
//
// It answers `POST /svc/{operation}` as the gateway forwards it, in memory,
// with a few sample items and an artifact larger than one read. Point the
// gateway's `work_items.url` at `http://127.0.0.1:PORT/svc` and its
// credential file at a file holding the value of MITZO_WORK_STUB_TOKEN
// (default `stub-token`). Nothing is stored; stopping it forgets every change.

import { createServer } from 'node:http';
import { createWorkStub } from '../src/data/work/stub.ts';

const port = Number(process.argv[2] ?? 3100);
const token = process.env.MITZO_WORK_STUB_TOKEN ?? 'stub-token';

let big = '';
while (big.length < 200 * 1024) big += `Line ${big.length} of a long plan — the reader opens it by range.\n`;

const stub = createWorkStub({
  items: [
    {
      id: 'outcome-1',
      summary: 'The new application on the kernel',
      workLevel: 'outcome',
      intent: 'One application the owner uses every day.',
      rationale: 'Retire today’s app.',
      acceptanceCriteria: ['Used daily for a week'],
    },
    { id: 'feature-1', summary: 'The Work tab', parentId: 'outcome-1', workLevel: 'feature', intent: 'Read and edit work items.' },
    {
      id: 'slice-1',
      summary: 'Tree, search and an item’s page',
      parentId: 'feature-1',
      workLevel: 'slice',
      intent: 'Port the screens.',
      acceptanceCriteria: ['The tree opens', 'A stale edit overwrites nothing'],
    },
    { id: 'outcome-2', summary: 'A garden shed', intent: 'Build it before winter.' },
  ],
  artifacts: [
    { id: 'a'.repeat(32), itemId: 'slice-1', filename: 'plan.md', title: 'A long plan', content: big },
  ],
});

createServer((req, res) => {
  const answer = (status, body) => {
    res.writeHead(status, { 'content-type': 'application/json' });
    res.end(JSON.stringify(body));
  };
  if (req.method !== 'POST' || !req.url?.startsWith('/svc/'))
    return answer(404, { ok: false, error: 'Not found' });
  if (req.headers['x-internal-token'] !== token)
    return answer(401, { ok: false, error: 'Internal token required' });
  let text = '';
  req.on('data', (c) => (text += c));
  req.on('end', () => {
    let body = null;
    try {
      body = JSON.parse(text);
    } catch {
      body = null;
    }
    const out = stub.handle(req.url.slice('/svc/'.length), body);
    answer(out.status, out.body);
  });
}).listen(port, '127.0.0.1', () => {
  console.log(`work-item stub on http://127.0.0.1:${port}/svc (in memory)`);
});
