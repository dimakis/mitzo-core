import { describe, expect, it } from 'vitest';
import { decodeWidths, DEFAULT_WIDTHS, fitPanels, widest, type Modes } from './panels';

const both: Modes = { navigation: 'expanded', conversations: 'expanded' };

describe('the desktop panels', () => {
  it('have the owner’s widths when there is room', () => {
    const wanted = { navigation: 200, conversations: 400 };
    expect(fitPanels(wanted, both, 1440)).toEqual(wanted);
  });

  it('shrink in a narrow window, never below their least, and leave the screen a third', () => {
    const wanted = { navigation: 320, conversations: 520 };
    const widths = fitPanels(wanted, both, 768);
    expect(widths.navigation).toBeGreaterThanOrEqual(144);
    expect(widths.conversations).toBeGreaterThanOrEqual(160);
    expect(768 - widths.navigation - widths.conversations - 12).toBeCloseTo(256);
  });

  it('take their folded width, or none when they are not shown', () => {
    expect(
      fitPanels(DEFAULT_WIDTHS, { navigation: 'collapsed', conversations: 'absent' }, 1440),
    ).toEqual({ navigation: 60, conversations: 0 });
  });

  it('grow only into what the screen can spare', () => {
    expect(widest('conversations', DEFAULT_WIDTHS, both, 1440)).toBe(520);
    // 800 wide: 168 of navigation, 12 of dividers and 267 of screen.
    expect(widest('conversations', DEFAULT_WIDTHS, both, 800)).toBeCloseTo(353.33);
  });

  it('refuse saved widths that are not widths', () => {
    expect(decodeWidths('{"navigation":150,"conversations":200}')).toEqual({
      navigation: 150,
      conversations: 200,
    });
    for (const raw of ['null', '{}', '{"navigation":"150","conversations":200}', 'x']) {
      expect(() => decodeWidths(raw)).toThrow();
    }
  });
});
