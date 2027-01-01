// The Capacitor adapter: the only file in the client that imports
// `@capacitor/*` (bridge-imports.test.ts enforces it). It maps the plugins
// onto `NativeBridge`.

import { App } from '@capacitor/app';
import { Capacitor, registerPlugin } from '@capacitor/core';
import { PushNotifications } from '@capacitor/push-notifications';
import type { AnswerDigests, NativeBridge, NativePush, Platform } from './bridge';

/** The app's own plugin: ios/App/App/PhoneAnswersPlugin.swift. */
const PhoneAnswers = registerPlugin<{ digests(): Promise<AnswerDigests> }>('PhoneAnswers');

const push: NativePush = {
  async answerDigests() {
    // The gateway serves this page to an app that can be older than it.
    return Capacitor.isPluginAvailable('PhoneAnswers') ? PhoneAnswers.digests() : null;
  },
  async requestPermission() {
    const p = await PushNotifications.requestPermissions();
    return p.receive === 'granted' ? 'granted' : p.receive === 'denied' ? 'denied' : 'prompt';
  },
  register: () => PushNotifications.register(),
  async onToken(fn) {
    await PushNotifications.addListener('registration', (t) => fn(t.value));
  },
  async onRegistrationError(fn) {
    await PushNotifications.addListener('registrationError', (e) => fn(e.error));
  },
  async onOpen(fn) {
    await PushNotifications.addListener('pushNotificationActionPerformed', (a) =>
      fn((a.notification.data ?? {}) as Record<string, unknown>),
    );
  },
};

function platform(): Platform {
  const p = Capacitor.getPlatform();
  return p === 'ios' || p === 'android' ? p : 'web';
}

/** The Capacitor bridge when running inside the Capacitor shell, else null. */
export function capacitorBridge(): NativeBridge | null {
  if (!Capacitor.isNativePlatform()) return null;
  return {
    platform: platform(),
    isNative: true,
    async appVersion() {
      const info = await App.getInfo();
      return `${info.version} (${info.build})`;
    },
    push,
  };
}
