// @vitest-environment node
// capacitor.config.ts: `npx cap` stops when the gateway's URL is missing or
// not https, rather than building an app that loads the bundled fallback.

import { afterEach, describe, expect, it, vi } from 'vitest';

async function load() {
  vi.resetModules();
  return import('../../capacitor.config');
}

afterEach(() => {
  vi.unstubAllEnvs();
});

describe('the Capacitor config', () => {
  it('refuses a missing gateway URL, saying how to set it', async () => {
    vi.stubEnv('MITZO_GATEWAY_URL', '');
    await expect(load()).rejects.toThrow(/MITZO_GATEWAY_URL is not set/);
  });

  it.each([
    ['http://127.0.0.1:8443', /must be https/],
    ['capacitor://localhost', /must be https/],
    ['not a url', /not a URL/],
    ['https://mac.example-tailnet.ts.net:8643/app', /origin only/],
  ])('refuses %s', async (value, error) => {
    vi.stubEnv('MITZO_GATEWAY_URL', value);
    await expect(load()).rejects.toThrow(error);
  });

  it('loads the client from the gateway, with the default or given bundle ID', async () => {
    vi.stubEnv('MITZO_GATEWAY_URL', 'https://mac.example-tailnet.ts.net:8643/');
    // Whatever the shell running the tests has exported, start from unset.
    vi.stubEnv('MITZO_BUNDLE_ID', undefined);
    const config = (await load()).default;
    expect(config.server).toEqual({
      url: 'https://mac.example-tailnet.ts.net:8643',
      cleartext: false,
    });
    expect(config.appId).toBe('dev.mitzo.core');
    vi.stubEnv('MITZO_BUNDLE_ID', '');
    expect((await load()).default.appId).toBe('dev.mitzo.core');
    vi.stubEnv('MITZO_BUNDLE_ID', 'org.example.mitzo');
    expect((await load()).default.appId).toBe('org.example.mitzo');
  });

  it('refuses a bundle ID that is not one', async () => {
    vi.stubEnv('MITZO_GATEWAY_URL', 'https://mac.example-tailnet.ts.net:8643');
    for (const bad of ['mitzo', 'dev..mitzo', 'dev.mitzo core', 'dev/mitzo']) {
      vi.stubEnv('MITZO_BUNDLE_ID', bad);
      await expect(load()).rejects.toThrow(/MITZO_BUNDLE_ID is not a bundle ID/);
    }
  });
});
