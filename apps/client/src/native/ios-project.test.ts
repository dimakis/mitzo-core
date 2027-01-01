// @vitest-environment node
// The iPhone app is built by the owner in Xcode, not by CI. These check what
// CI can: the Xcode project is whole, the secret that answers an approval is
// the app's alone, and the Swift package's own tests pass.

import { execFile } from 'node:child_process';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const IOS = fileURLToPath(new URL('../../ios', import.meta.url));
const read = (path: string) => readFileSync(join(IOS, path), 'utf8');

const EXTENSIONS = ['NotificationService', 'NotificationView'];

describe('the Xcode project', () => {
  const project = read('App/App.xcodeproj/project.pbxproj');
  const ID = /\b[0-9A-F]{24}\b/g;

  it('names nothing that it does not have, and has nothing twice', () => {
    const defined = [...project.matchAll(/^\t\t([0-9A-F]{24}) .*= \{/gm)].map((m) => m[1]);
    expect(new Set(defined).size).toBe(defined.length);
    // The project's own entry in its list of targets' attributes is a use.
    const uses = new Set(project.match(ID));
    expect([...uses].filter((id) => !defined.includes(id))).toEqual([]);
  });

  it.each(['App', ...EXTENSIONS, 'MitzoWatch'])('builds every Swift file of %s', (target) => {
    const files = readdirSync(join(IOS, 'App', target)).filter((f) => f.endsWith('.swift'));
    expect(files).not.toEqual([]);
    const named = new RegExp(`/\\* ${target} \\*/ = \\{\\n\\t\\t\\tisa = PBXNativeTarget;[^}]*\\};`);
    const phase = named.exec(project)?.[0].match(/([0-9A-F]{24}) \/\* Sources \*\//)?.[1];
    const sources = project.split(`\t\t${phase} /* Sources */ = {`)[1]?.split('\n\t\t};')[0];
    for (const f of files) expect(sources).toContain(`/* ${f} in Sources */`);
  });
});

describe('the buttons of a notification', () => {
  it('the views are used for both categories of an approval', () => {
    const buttons = read('PhoneAnswers/Sources/PhoneAnswers/Buttons.swift');
    const categories = [...buttons.matchAll(/^public let (\w+Category) = "([\w-]+)"/gm)];
    expect(categories).toHaveLength(2);
    const phone = read('App/NotificationView/Info.plist');
    const watch = read('App/MitzoWatch/WatchApp.swift');
    for (const [, name, value] of categories) {
      expect(phone).toContain(`<string>${value}</string>`);
      expect(watch).toContain(`category: ${name})`);
    }
  });

  it('Approve is never registered with iOS', () => {
    const registered = read('App/App/NotificationAnswers.swift').match(/title: "(\w+)"/g);
    expect(registered).toEqual(['title: "Review"', 'title: "Reject"']);
  });
});

describe("the phone's two secrets", () => {
  const groups = (path: string) => read(path).match(/\$\(AppIdentifierPrefix\)[^<]*/g) ?? [];
  const reads = '$(AppIdentifierPrefix)$(MITZO_BUNDLE_ID).reads';
  const answers = '$(AppIdentifierPrefix)$(MITZO_BUNDLE_ID)';

  it('the extensions have only the one that reads', () => {
    for (const t of EXTENSIONS) {
      expect(groups(`App/${t}/${t}.entitlements`)).toEqual([reads]);
      expect(groups(`App/${t}/Info.plist`)).toEqual([reads]);
    }
  });

  it('the app has both, and shares only the one that reads', () => {
    expect(groups('App/App/App.entitlements')).toEqual([reads]);
    expect(groups('App/App/Info.plist')).toEqual([reads, answers]);
  });

  it('the Watch app has neither', () => {
    expect(groups('App/MitzoWatch/Info.plist')).toEqual([]);
    expect(readdirSync(join(IOS, 'App/MitzoWatch')).filter((f) => f.endsWith('.entitlements'))).toEqual([]);
  });
});

// Slow where it was never built, so only in CI, and by hand with
// `swift test` in ios/PhoneAnswers. CI without Swift fails: it does not pass
// having run nothing. Not execFileSync: Vitest fails a run whose worker says
// nothing for a minute, and names no test.
describe('the Swift package', () => {
  it.runIf(process.env.CI)('passes its tests', { timeout: 600_000 }, async () => {
    const options = { cwd: join(IOS, 'PhoneAnswers'), timeout: 580_000, maxBuffer: 64 * 1024 * 1024 };
    const { error, said } = await new Promise<{ error: Error | null; said: string }>((done) => {
      execFile('swift', ['test'], options, (error, out, err) => done({ error, said: `${out}\n${err}` }));
    });
    expect(error, said.slice(-8_000)).toBeNull();
    expect(said).toMatch(/Executed [1-9]\d* tests, with 0 failures/);
  });
});
