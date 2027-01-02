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

// Nor has it `subtle`, with which the client checks what a chat is told. This
// is SHA-256, the one digest it asks for (FIPS 180-4).
if (crypto.subtle === undefined) {
  const primes = Array.from({ length: 312 }, (_, i) => i).filter(
    (n) => n > 1 && !Array.from({ length: n }, (_, d) => d).some((d) => d > 1 && n % d === 0),
  );
  const fraction = (x: number) => ((x - Math.floor(x)) * 2 ** 32) | 0;
  const K = primes.map((p) => fraction(Math.cbrt(p)));
  const turn = (x: number, by: number) => (x >>> by) | (x << (32 - by));
  const sha256 = (bytes: Uint8Array): ArrayBuffer => {
    const padded = new DataView(new ArrayBuffer(((bytes.length + 72) >> 6) << 6));
    bytes.forEach((b, i) => padded.setUint8(i, b));
    padded.setUint8(bytes.length, 0x80);
    padded.setUint32(padded.byteLength - 4, bytes.length * 8);
    const hash = primes.slice(0, 8).map((p) => fraction(Math.sqrt(p)));
    for (let at = 0; at < padded.byteLength; at += 64) {
      const w = Array.from({ length: 16 }, (_, i) => padded.getInt32(at + i * 4));
      let [a, b, c, d, e, f, g, h] = hash;
      for (let i = 0; i < 64; i += 1) {
        if (i >= 16) {
          const [x, y] = [w[i - 15], w[i - 2]];
          const s0 = turn(x, 7) ^ turn(x, 18) ^ (x >>> 3);
          const s1 = turn(y, 17) ^ turn(y, 19) ^ (y >>> 10);
          w[i] = (w[i - 16] + s0 + w[i - 7] + s1) | 0;
        }
        const s1 = turn(e, 6) ^ turn(e, 11) ^ turn(e, 25);
        const t1 = (h + s1 + ((e & f) ^ (~e & g)) + K[i] + w[i]) | 0;
        const s0 = turn(a, 2) ^ turn(a, 13) ^ turn(a, 22);
        const t2 = (s0 + ((a & b) ^ (a & c) ^ (b & c))) | 0;
        [a, b, c, d, e, f, g, h] = [(t1 + t2) | 0, a, b, c, (d + t1) | 0, e, f, g];
      }
      [a, b, c, d, e, f, g, h].forEach((v, i) => (hash[i] = (hash[i] + v) | 0));
    }
    const out = new DataView(new ArrayBuffer(32));
    hash.forEach((v, i) => out.setInt32(i * 4, v));
    return out.buffer;
  };
  Object.defineProperty(crypto, 'subtle', {
    configurable: true,
    value: { digest: async (_: string, bytes: Uint8Array) => sha256(bytes) },
  });
}

// A link the client's own router did not take leads out of the preview, where
// nothing opens: say so, and where it goes.
document.addEventListener('click', (e) => {
  const link = e.target instanceof Element ? e.target.closest('a[href]') : null;
  if (!link || e.defaultPrevented) return;
  e.preventDefault();
  tell(`The preview can’t open ${link.getAttribute('href')}.`);
});
