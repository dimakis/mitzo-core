import { describe, expect, it } from 'vitest';
import { clientRoute } from './route';

const ORIGIN = 'https://mac.example-tailnet.ts.net:8643';

describe('clientRoute', () => {
  it.each([
    ['/', '/'],
    ['/needs-you?item=approval_waiting%3A7%3Ag1.1', '/needs-you?item=approval_waiting%3A7%3Ag1.1'],
    ['/chat/7#end', '/chat/7#end'],
  ])('opens %s on the gateway', (path, want) => {
    expect(clientRoute(path, ORIGIN)).toBe(want);
  });

  it.each([
    '//evil.example/x',
    'https://evil.example/',
    'http://mac.example-tailnet.ts.net:8643/',
    'https://mac.example-tailnet.ts.net:9999/',
    'javascript:alert(1)',
    'needs-you',
    '',
    '/\\evil.example',
    '/%2F%2Fevil.example',
    '/%5Cevil.example',
  ])('refuses %s', (path) => {
    expect(clientRoute(path, ORIGIN)).toBeNull();
  });

  it('refuses what is not a string', () => {
    expect(clientRoute(undefined, ORIGIN)).toBeNull();
    expect(clientRoute({ path: '/' }, ORIGIN)).toBeNull();
  });
});
