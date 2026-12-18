// The gateway's Needs-you answer is checked member by member before any
// screen reads it: a malformed one is refused, never rendered.

import { describe, expect, it } from 'vitest';
import { createGateway, parseNeedsYouView } from '../gateway';
import { approvalItem, storageItem, viewOf } from './test-fixtures';

const json = (body: unknown) =>
  new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } });

describe('the Needs-you answer', () => {
  it('a well-formed list passes unchanged', () => {
    const v = viewOf([approvalItem(), storageItem()]);
    expect(parseNeedsYouView(JSON.parse(JSON.stringify(v)))).toEqual(v);
  });

  it('an item without detail gets an empty one', () => {
    const { detail: _, ...item } = storageItem();
    const v = parseNeedsYouView({ sources: viewOf([]).sources, items: [item] });
    expect(v?.items[0].detail).toEqual({});
  });

  it.each([
    ['a resolve entry with no `by`', { resolve: [{ action: 'x' }] }],
    ['a command with no method', { resolve: [{ by: 'command', command: {} }] }],
    ['a command that is not an object', { resolve: [{ by: 'command', command: 'op.approve' }] }],
    ['needs that are not strings', { resolve: [{ by: 'command', command: { method: 'm' }, needs: [1] }] }],
    ['an outside step with a text `until`', { resolve: [{ by: 'outside', action: 'x', until: 'soon' }] }],
    ['detail that is not an object', { detail: 'x' }],
    ['no reason', { reason: undefined }],
    ['a session that is a number', { session: 7 }],
  ])('%s is refused', (_, change) => {
    const item = { ...approvalItem(), ...change };
    expect(parseNeedsYouView({ sources: viewOf([]).sources, items: [item] })).toBeNull();
  });

  it('a source with an unknown health is refused', () => {
    expect(
      parseNeedsYouView({ sources: [{ source: 'kernel', cursor: 'start', health: 'fine' }], items: [] }),
    ).toBeNull();
  });

  it('the client refuses a malformed answer as unexpected_answer', async () => {
    const gw = createGateway(async () =>
      json({ needs_you: { sources: [], items: [{ ...approvalItem(), resolve: [{ by: 'command' }] }] } }),
    );
    expect(await gw.needsYou('c1.1.0')).toEqual({
      ok: false,
      refusal: { source: 'network', code: 'unexpected_answer' },
    });
  });
});
