// The bridge for this run, chosen once at startup: the first adapter that
// recognises its shell, else the web. A new shell adds its adapter here.

import type { NativeBridge } from './bridge';
import { capacitorBridge } from './capacitor';
import { webBridge } from './web';

let chosen: NativeBridge | null = null;

export function nativeBridge(): NativeBridge {
  chosen ??= capacitorBridge() ?? webBridge;
  return chosen;
}

export type {
  AnswerDigests,
  NativeBridge,
  NativePush,
  NotificationData,
  Platform,
} from './bridge';
