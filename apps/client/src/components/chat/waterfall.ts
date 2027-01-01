// The path of one piece of the wordmark as it falls, bounces on the composer
// and fades: today's lib/waterfall.ts. Time runs from 0 to 1, so the same path
// runs backwards.

export const LOGO = { width: 192, height: 70 };
/** A piece is a square of the wordmark, this wide. */
export const PIECE = 3;

export interface Piece {
  x: number;
  y: number;
  delay: number;
  fall: number;
  contact: number;
  spread: number;
  hops: number;
  height: number;
  skid: number;
  sway: number;
  direction: number;
}

export function piece(x: number, y: number, random = Math.random): Piece {
  const r = random();
  const s = random();
  const drift = random();
  const bounce = random();
  const outwards = x < LOGO.width / 2 ? -1 : 1;
  return {
    x,
    y,
    delay: (y / LOGO.height) * 0.06 + r * 0.05,
    fall: 0.33 + r * 0.06,
    contact: 0.34 + bounce * 0.16,
    spread: r,
    hops: 3 + Math.floor(s * 3),
    height: 19 + bounce * 26,
    skid: 22 + drift * 50,
    sway: 6 + s * 17,
    direction: random() < 0.35 ? -outwards : outwards,
  };
}

const between = (low: number, value: number, high: number) => Math.max(low, Math.min(high, value));

/** Where `p` is at `time`, in a space `width` by `height`, kept between `left` and `right`. */
export function place(
  p: Piece,
  time: number,
  width: number,
  height: number,
  left: number,
  right: number,
): { x: number; y: number; alpha: number } {
  const x = (width - LOGO.width) / 2 + p.x;
  const y = height * 0.4 - LOGO.height / 2 + p.y;
  const floor = height - PIECE;
  const falling = (time - p.delay) / p.fall;
  const landing = between(
    left,
    width / 2 + (p.x - LOGO.width / 2) * 1.45 + (p.spread - 0.5) * 28,
    right - PIECE,
  );
  if (falling < 0) return { x, y, alpha: 1 };
  if (falling < 1) {
    return {
      x:
        x +
        (landing - x) * falling ** 0.75 +
        Math.sin(falling * 5 + p.spread * 6) * falling * 4,
      y: y + (floor - y) * falling ** 2,
      alpha: 0.85 - 0.3 * falling,
    };
  }
  const contact = (time - p.delay - p.fall) / p.contact;
  if (contact >= 1) return { x: landing, y: floor, alpha: 0 };
  const wander =
    Math.sin(contact * Math.PI * (2 + p.spread * 3)) * p.sway * Math.sin(contact * Math.PI);
  const bounce =
    Math.abs(Math.sin(contact * Math.PI * p.hops)) * (1 - contact) ** 1.25 * p.height;
  return {
    x: between(left, landing + p.direction * p.skid * contact + wander, right - PIECE),
    y: floor - bounce,
    alpha: 0.72 * (1 - contact) ** 0.65,
  };
}
