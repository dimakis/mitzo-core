// What Mitzo's preview takes away from a page, given back in memory, before
// any of the client runs; and every failure shown above the page, by the
// shell that frames it (shell.html). The first import of page.ts.

/** What the page tells the shell. */
export type Told =
  | { mitzoPreview: 'ready'; state: string; states: { id: string; label: string }[] }
  | { mitzoPreview: 'said'; text: string };

/** The frame is sandboxed, so its parent has no origin to name here. */
export const post = (message: Told) => window.parent.postMessage(message, '*');

export const tell = (text: string) => post({ mitzoPreview: 'said', text });

const why = (e: unknown) => (e instanceof Error ? `${e.name}: ${e.message}` : String(e));
window.addEventListener('error', (e) => tell(`The page failed. ${why(e.error ?? e.message)}`));
window.addEventListener('unhandledrejection', (e) => tell(`The page failed. ${why(e.reason)}`));

/** Storage for as long as this page is open. */
class MemoryStorage implements Storage {
  constructor(private readonly kept = new Map<string, string>()) {}
  get length() {
    return this.kept.size;
  }
  key(i: number) {
    return [...this.kept.keys()][i] ?? null;
  }
  getItem(k: string) {
    return this.kept.get(k) ?? null;
  }
  setItem(k: string, v: string) {
    this.kept.set(k, String(v));
  }
  removeItem(k: string) {
    this.kept.delete(k);
  }
  clear() {
    this.kept.clear();
  }
}

const give = (name: string, value: unknown) =>
  Object.defineProperty(window, name, { configurable: true, value });

// The look the owner uses. Settings changes it until the page opens again.
give(
  'localStorage',
  new MemoryStorage(
    new Map([
      ['mitzo-theme', 'dark'],
      ['mitzo-accent', 'mint'],
      ['mitzo-font', 'georgia'],
    ]),
  ),
);
give('sessionStorage', new MemoryStorage());
// In the phone app the frame also has the native shell's own bridge, which
// would make the client think that it is the app. That bridge, `window.webkit`,
// can't be redefined; Capacitor asks for this one first.
give('CapacitorCustomPlatform', { name: 'web', plugins: {} });

// Only a secure page has `randomUUID`, and the frame may not be one.
if (typeof crypto.randomUUID !== 'function') {
  crypto.randomUUID = () => {
    const b = crypto.getRandomValues(new Uint8Array(16));
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    const hex = Array.from(b, (n) => n.toString(16).padStart(2, '0')).join('');
    return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
  };
}

// A link the client's own router did not take leads out of the preview, where
// nothing opens: say so, and where it goes.
document.addEventListener('click', (e) => {
  const link = e.target instanceof Element ? e.target.closest('a[href]') : null;
  if (!link || e.defaultPrevented) return;
  e.preventDefault();
  tell(`The preview can’t open ${link.getAttribute('href')}.`);
});
