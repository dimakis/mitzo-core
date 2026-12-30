// How wide the desktop panels are, from today's lib/desktop-panel-layout.ts:
// the owner's widths, shrunk to leave the screen usable in a narrower window,
// without forgetting them.

export const LIMITS = {
  navigation: { min: 144, max: 320, default: 168, collapsed: 60 },
  conversations: { min: 160, max: 520, default: 280, collapsed: 36 },
};
export type Panel = keyof typeof LIMITS;
export type Widths = Record<Panel, number>;
export type Modes = Record<Panel, 'expanded' | 'collapsed' | 'absent'>;

const PANELS = Object.keys(LIMITS) as Panel[];
export const DEFAULT_WIDTHS: Widths = {
  navigation: LIMITS.navigation.default,
  conversations: LIMITS.conversations.default,
};

/** The divider's width in desktop.css. */
const DIVIDER = 6;
/** What the screen between the panels keeps. */
const minimumCenter = (available: number) => Math.min(320, available / 3);

export function fitPanels(preferred: Widths, modes: Modes, available: number): Widths {
  const widths = { ...preferred };
  let fixed = 0;
  let extra = 0;
  for (const panel of PANELS) {
    const limits = LIMITS[panel];
    if (modes[panel] !== 'expanded') {
      widths[panel] = modes[panel] === 'collapsed' ? limits.collapsed : 0;
      fixed += widths[panel];
      continue;
    }
    widths[panel] = Math.max(limits.min, Math.min(limits.max, preferred[panel]));
    fixed += limits.min + DIVIDER;
    extra += widths[panel] - limits.min;
  }
  const budget = Math.max(0, available - minimumCenter(available) - fixed);
  const ratio = extra > 0 ? Math.min(1, budget / extra) : 1;
  for (const panel of PANELS) {
    if (modes[panel] === 'expanded') {
      widths[panel] = LIMITS[panel].min + (widths[panel] - LIMITS[panel].min) * ratio;
    }
  }
  return widths;
}

/** The widest `panel` can be made now, beside the others as they are. */
export function widest(panel: Panel, widths: Widths, modes: Modes, available: number): number {
  const used = PANELS.reduce(
    (total, p) => total + widths[p] + (modes[p] === 'expanded' ? DIVIDER : 0),
    0,
  );
  const room = widths[panel] + available - used - minimumCenter(available);
  return Math.max(LIMITS[panel].min, Math.min(LIMITS[panel].max, room));
}

/** Widths as they were saved; anything else is an error, and the defaults are used. */
export function decodeWidths(raw: string): Widths {
  const value: unknown = JSON.parse(raw);
  const saved = value as Partial<Record<Panel, unknown>> | null;
  if (!saved || !PANELS.every((p) => Number.isFinite(saved[p]))) {
    throw new Error('not panel widths');
  }
  return { navigation: Number(saved.navigation), conversations: Number(saved.conversations) };
}
