// Every code in the kernel's closed lists has display text, and the client's
// event list is the kernel's. Read from the schemas and the gateway's source,
// so a new code fails here until it has text.

import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import { KNOWN_EVENT_TYPES } from './events';
import { GATEWAY_CODES } from './gateway';
import {
  CALLER_REFUSALS,
  COMMAND_REFUSALS,
  GATEWAY_REFUSALS,
  KNOWLEDGE_REASONS,
  READ_REFUSALS,
  describeRefusal,
} from './refusals';

// Tests run from apps/client (the vitest root); the repository is two up.
const root = resolve(process.cwd(), '../..');
const read = (path: string) => readFileSync(resolve(root, path), 'utf8');
const schema = (name: string) => JSON.parse(read(`schemas/client/v1/${name}`));
const refusalCodes = (name: string): string[] =>
  schema(name).$defs.refusal.properties?.code?.enum ?? schema(name).$defs.refusal.enum;

describe('closed lists', () => {
  it.each([
    ['command.schema.json', COMMAND_REFUSALS],
    ['caller.schema.json', CALLER_REFUSALS],
    ['event-methods.schema.json', READ_REFUSALS],
  ])('%s: every refusal code has text, and no text is for a code that is not', (name, table) => {
    const codes = refusalCodes(name);
    expect(codes.length).toBeGreaterThan(0);
    expect(Object.keys(table).sort()).toEqual([...codes].sort());
    for (const c of codes) {
      expect(table[c].text.length).toBeGreaterThan(0);
      expect(table[c].next.length).toBeGreaterThan(0);
    }
  });

  it("the gateway's codes are the gateway's own list, and each has text", () => {
    const source = read('apps/gateway/src/kernel.rs');
    const fn = source.slice(source.indexOf('pub fn code_str'));
    const codes = [...fn.matchAll(/=> "([a-z_]+)"/g)].map((m) => m[1]);
    expect(codes.length).toBeGreaterThan(0);
    expect([...GATEWAY_CODES].sort()).toEqual([...codes].sort());
    expect(Object.keys(GATEWAY_REFUSALS).sort()).toEqual([...codes].sort());
  });

  it('every reason for no knowledge has text, and no text is for a reason that is not', () => {
    const found = ['apps/services/src/knowledge.rs', 'apps/services/src/knowledge/part.rs'].flatMap((path) => {
      const source = read(path);
      const at = source.indexOf('pub fn code(&self)');
      return [...source.slice(at, source.indexOf('\n}\n', at)).matchAll(/=> "([a-z_]+)"/g)];
    });
    const gateway = /const NOT_CHECKED: &str = "([a-z_]+)"/.exec(read('apps/gateway/src/instructions.rs'));
    const codes = [...found, gateway!].map((m) => m[1]);
    expect(codes.length).toBeGreaterThan(5);
    expect(Object.keys(KNOWLEDGE_REASONS).sort()).toEqual([...codes].sort());
  });

  it("the known event types are the kernel's list", () => {
    const types: string[] = schema('event.schema.json').properties.type.enum;
    expect([...KNOWN_EVENT_TYPES].sort()).toEqual([...types].sort());
  });

  it('an unknown code is named, never blank', () => {
    const d = describeRefusal({ source: 'command', code: 'from_a_newer_kernel' });
    expect(d.text).toContain('from_a_newer_kernel');
    expect(describeRefusal({ source: 'gateway', code: 'constructor' }).text).toContain(
      'constructor',
    );
    const why = 'from_newer_services';
    expect(describeRefusal({ source: 'gateway', code: 'knowledge_unavailable', why }).text).toContain(why);
  });
});
