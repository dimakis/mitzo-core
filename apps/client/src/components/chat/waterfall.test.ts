import { expect, it } from 'vitest';
import { LOGO, PIECE, piece, place } from './waterfall';

const [width, height, left, right] = [390, 600, 20, 370];

it('a piece starts in the wordmark, stays over the composer and ends faded', () => {
  for (const chance of [0, 0.5, 0.999]) {
    for (const [x, y] of [
      [0, 0],
      [96, 33],
      [189, 69],
    ]) {
      const p = piece(x, y, () => chance);
      const at = (time: number) => place(p, time, width, height, left, right);
      expect(at(0)).toMatchObject({
        x: (width - LOGO.width) / 2 + x,
        y: height * 0.4 - LOGO.height / 2 + y,
      });
      expect(at(0).alpha).toBeGreaterThanOrEqual(0.85);
      for (let t = 0; t <= 1; t += 0.02) {
        expect(at(t).y).toBeLessThanOrEqual(height - PIECE);
        expect(at(t).alpha).toBeGreaterThanOrEqual(0);
      }
      const end = at(1);
      expect(end.alpha).toBe(0);
      expect(end.x).toBeGreaterThanOrEqual(left);
      expect(end.x).toBeLessThanOrEqual(right - PIECE);
    }
  }
});
