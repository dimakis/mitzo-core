// @vitest-environment node
// The preview as the command writes it: one file, small enough for Mitzo's
// preview, that loads nothing; and nothing of it in the app's own build.

import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import type { Browser, Page } from 'playwright-core';
import { build } from 'vite';
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest';
import { MAX_BYTES } from './build';
import { STATES } from './data/states';
import { madeUp, noMadeUpData } from './guard';

const ROOT = fileURLToPath(new URL('..', import.meta.url));

let dir: string;
let html: string;

beforeAll(() => {
  dir = mkdtempSync(join(tmpdir(), 'mitzo-preview-'));
  const out = join(dir, 'preview.html');
  execFileSync('npm', ['run', '--silent', 'preview:page', '--', out], { cwd: ROOT });
  html = readFileSync(out, 'utf8');
}, 120_000);

afterAll(() => rmSync(dir, { recursive: true, force: true }));

/** The client's page, which the shell holds as a string. */
function clientPage(): string {
  const held = /const PAGE = (".*");$/m.exec(html);
  if (!held) throw new Error('the shell holds no page');
  return JSON.parse(held[1]) as string;
}

/** The markup alone: what the scripts and styles hold is not it. */
const markup = (page: string) => page.replace(/(<(script|style)[^>]*>)[\s\S]*?<\/\2>/g, '$1');
const styles = (page: string) => [...page.matchAll(/<style>([\s\S]*?)<\/style>/g)].map((m) => m[1]).join('\n');

describe('the file', () => {
  it('is small enough for Mitzo’s preview', () => {
    expect(Buffer.byteLength(html)).toBeLessThan(MAX_BYTES);
  });

  it('has no address to load anything from', () => {
    for (const page of [html, clientPage()]) {
      expect(markup(page)).not.toMatch(/<link|<base|\s(src|href|srcset)=/);
      const urls = [...styles(page).matchAll(/url\(\s*["']?([^"')]*)/g)].map((m) => m[1]);
      expect(urls.filter((u) => !u.startsWith('data:') && !u.startsWith('#'))).toEqual([]);
      expect(styles(page)).not.toContain('@import');
      for (const name of readdirSync(join(ROOT, 'public'))) {
        expect(page).not.toMatch(new RegExp(`["'\`(]/${name.replaceAll('.', '\\.')}`));
      }
    }
  });

  it('leaves no room for a phone’s safe areas, which Mitzo’s viewer is already inside', () => {
    expect(html).not.toContain('safe-area-inset');
    expect(markup(html)).not.toContain('viewport-fit');
  });

  it('names its commit', () => {
    const commit = execFileSync('git', ['log', '-1', '--format=%h'], { cwd: ROOT, encoding: 'utf8' }).trim();
    expect(html).toMatch(new RegExp(`class="preview-commit">${commit}[ <]`));
  });
});

// ubuntu-latest has Chrome. Elsewhere, name one in PREVIEW_BROWSER, and what
// it needs to start in PREVIEW_BROWSER_ARGS.
const CHROME =
  process.env.PREVIEW_BROWSER ??
  ['/usr/bin/google-chrome', '/usr/bin/chromium'].find((path) => existsSync(path));

describe.skipIf(!CHROME)('in a browser (skipped without one: see PREVIEW_BROWSER in page.test.ts)', () => {
  let browser: Browser;
  /** One for all the tests: a browser in a single process opens no second. */
  let page: Page;
  /** The last the browser's own process said, which Playwright's errors leave out. */
  const log = () =>
    readFileSync(join(dir, 'browser.log'), 'utf8')
      .split('\n')
      .filter((line) => !/<launching>|\bdbus\b/.test(line))
      .slice(-15)
      .map((line) => line.replace(/^\S+ pw:browser /, '').slice(0, 200))
      .join('\n');
  beforeAll(async () => {
    // Playwright reads these once, when it loads.
    vi.stubEnv('DEBUG', 'pw:browser');
    vi.stubEnv('DEBUG_FILE', join(dir, 'browser.log'));
    const { chromium } = await import('playwright-core');
    vi.unstubAllEnvs();
    browser = await chromium.launch({
      executablePath: CHROME,
      args: process.env.PREVIEW_BROWSER_ARGS?.split(' ') ?? [],
    });
    page = await browser.newPage();
    page.setDefaultTimeout(10_000);
  }, 60_000);
  afterAll(() => browser?.close());

  it('opens every tab and every example, in a frame as closed as Mitzo’s', { timeout: 120_000 }, async () => {
    try {
      await useIt();
    } catch (e) {
      throw withLog(e);
    }
  });

  // Mitzo's viewer on an iPhone is about this big.
  it('shows a chat and its whole composer in Mitzo’s small viewer', { timeout: 60_000 }, async () => {
    try {
      const { shell, app, wrong } = await openIt({ width: 358, height: 565 });
      await app.getByRole('link', { name: /Plan the vegetable garden/ }).first().click();
      const field = app.getByRole('textbox', { name: 'Message' });
      await field.waitFor();
      /** Where `part` is in the viewer, which a finger reaches without scrolling the shell. */
      const box = async (part: typeof field) => {
        const at = await part.boundingBox();
        if (!at) throw new Error('not on the screen');
        return at;
      };
      const messages = await box(app.locator('.chat-messages'));
      expect(messages.height).toBeGreaterThan(250);
      const composer = await box(app.locator('.chat-input'));
      expect(composer.y).toBeGreaterThanOrEqual(messages.y + messages.height - 1);
      expect(composer.y + composer.height).toBeLessThanOrEqual(565);
      const scrolls = await shell.locator('html').evaluate((e) => e.scrollHeight - e.clientHeight);
      expect(scrolls).toBe(0);
      await field.click();
      const writing = await box(app.locator('.chat-input'));
      expect(writing.y + writing.height).toBeLessThanOrEqual(565);
      expect(wrong).toEqual([]);
    } catch (e) {
      throw withLog(e);
    }
  });

  // The app puts `window.webkit` in every frame, and no page can redefine it.
  // Last, as the script stays with the page that the tests share.
  it('opens in Mitzo’s own iPhone app, and does not think that it is the app', { timeout: 60_000 }, async () => {
    try {
      await page.addInitScript(() => {
        Object.defineProperty(window, 'webkit', { value: { messageHandlers: { bridge: {} } } });
      });
      const { shell, app, wrong } = await openIt({ width: 358, height: 565 });
      await app.getByRole('navigation', { name: 'Main navigation' }).waitFor();
      expect(await shell.getByLabel('Example').locator('option').count()).toBe(STATES.length);
      expect(await shell.getByRole('alert').isVisible()).toBe(false);
      const seen = await app.locator('html').evaluate(() => {
        const w = window as unknown as { webkit?: object; Capacitor: { getPlatform(): string } };
        return { bridge: !!w.webkit, platform: w.Capacitor.getPlatform() };
      });
      expect(seen).toEqual({ bridge: true, platform: 'web' });
      expect(wrong).toEqual([]);
    } catch (e) {
      throw withLog(e);
    }
  });

  const withLog = (e: unknown) => {
    const why = e instanceof Error ? e.message : String(e);
    return new Error(`${why}\nChrome ${browser.version()}:\n${log()}`, { cause: e });
  };

  /** The preview in a frame as closed as Mitzo’s, and what goes wrong in it. */
  async function openIt(viewport: { width: number; height: number }) {
    await page.setViewportSize(viewport);
    // The page around it has an address, as Mitzo's has. Chrome 159 stops on
    // a sandboxed frame in a page that has none (`setContent` on about:blank).
    const host = join(dir, 'host.html');
    const framed = html.replaceAll('&', '&amp;').replaceAll('"', '&quot;');
    writeFileSync(
      host,
      `<!doctype html><meta charset="utf-8"><body style="margin:0"><iframe sandbox="allow-scripts" style="display:block;border:0;width:100%;height:100vh" srcdoc="${framed}"></iframe>`,
    );
    const at = pathToFileURL(host).href;
    const wrong: string[] = [];
    page.removeAllListeners();
    page.on('pageerror', (e) => wrong.push(`failed: ${e.message}`));
    page.on('request', (r) => {
      if (!/^(data|blob|about):/.test(r.url()) && r.url() !== at) wrong.push(`asked for ${r.url()}`);
    });
    await page.goto(at);
    const shell = page.frameLocator('iframe');
    return { shell, app: shell.frameLocator('iframe'), wrong };
  }

  async function useIt() {
    const { shell, app, wrong } = await openIt({ width: 390, height: 844 });
    const said = shell.getByRole('alert');

    const nav = app.getByRole('navigation', { name: 'Main navigation' });
    await nav.waitFor();
    for (const name of ['Chats', 'Inbox', 'Work', 'More', 'Today']) {
      await nav.getByRole('link', { name: new RegExp(`^${name}`) }).click();
      await app.getByRole('heading', { name: new RegExp(`^${name}`) }).first().waitFor();
    }
    // The client's own images are in the file.
    const images = app.locator('img');
    for (let i = 0; i < (await images.count()); i++) {
      expect(await images.nth(i).evaluate((img: HTMLImageElement) => img.complete && img.naturalWidth)).toBeGreaterThan(0);
    }

    await app.getByRole('link', { name: /Speed up the importer/ }).first().click();
    // The card's last row can be tapped: the tab bar is not over it.
    await app.getByRole('button', { name: 'Switch this chat to Auto' }).click({ trial: true });
    await app.getByRole('button', { name: 'Approve' }).click();
    await app.getByText('The index is in place').waitFor();
    expect(await said.isVisible()).toBe(false);

    const example = shell.getByLabel('Example');
    for (const { id, label } of STATES) {
      await example.selectOption(id);
      await expect.poll(() => example.locator('option:checked').textContent()).toBe(label);
      await app.getByRole(id === 'signed-out' ? 'button' : 'heading').first().waitFor();
      expect(await said.isVisible(), label).toBe(false);
    }
    // A card's last row can be tapped: the tab bar is not over it.
    await example.selectOption('allow');
    await app.getByRole('button', { name: 'Allow in this chat' }).click();
    await app.getByText('from 10:30 to 11:30').waitFor();
    expect(wrong).toEqual([]);
  }
});

describe('the app’s own build', () => {
  it('knows what is made up', () => {
    const files = [
      'preview/gateway.ts',
      'src/data/chat/test-fixtures.ts?x',
      'src/data/work/stub.ts',
      'src/pages/navigation.test.tsx',
      'src/data/work/store.ts',
      'src/App.tsx',
    ].map((f) => join(ROOT, f));
    expect(madeUp(ROOT, files)).toEqual([
      'preview/gateway.ts',
      'src/data/chat/test-fixtures.ts',
      'src/data/work/stub.ts',
      'src/pages/navigation.test.tsx',
    ]);
  });

  const bundle = (input: string) =>
    build({
      root: ROOT,
      configFile: false,
      publicDir: false,
      logLevel: 'silent',
      plugins: [noMadeUpData()],
      build: { write: false, minify: false, rollupOptions: { input: join(ROOT, input) } },
    });

  it('fails when it would hold any of it', { timeout: 60_000 }, async () => {
    await expect(bundle('src/data/needs-you/test-fixtures.ts')).rejects.toThrow(/made-up data or the preview: src\/data\/needs-you\/test-fixtures\.ts/);
    await expect(bundle('src/data/events.ts')).resolves.toBeDefined();
  });

  it('is guarded by the client’s own configuration', () => {
    expect(readFileSync(join(ROOT, 'vite.config.ts'), 'utf8')).toMatch(/plugins: \[.*noMadeUpData\(\)/);
  });
});
