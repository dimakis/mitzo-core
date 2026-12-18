// The browser's bridge: no native shell, so nothing to do.

import type { NativeBridge } from './bridge';

export const webBridge: NativeBridge = {
  platform: 'web',
  isNative: false,
  appVersion: async () => null,
  push: null,
};
