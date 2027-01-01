// How the app looks on this device: theme, accent and font, from today's
// hooks/useTheme.ts and hooks/useAppearance.ts. They are attributes of the
// page that styles/tokens.css reads, set before the first render.

import { create } from 'zustand';

export const THEMES = [
  { value: 'system', label: 'System' },
  { value: 'light', label: 'Light' },
  { value: 'dark', label: 'Dark' },
] as const;
export const ACCENTS = [
  { value: 'lavender', label: 'Lavender' },
  { value: 'teal', label: 'Teal' },
  { value: 'rose', label: 'Rose' },
  { value: 'amber', label: 'Amber' },
  { value: 'blue', label: 'Blue' },
  { value: 'mint', label: 'Mint' },
  { value: 'coral', label: 'Coral' },
  { value: 'plum', label: 'Plum' },
] as const;
export const FONTS = [
  { value: 'system', label: 'System' },
  { value: 'arial', label: 'Arial' },
  { value: 'georgia', label: 'Georgia' },
  { value: 'verdana', label: 'Verdana' },
  { value: 'trebuchet', label: 'Trebuchet MS' },
  { value: 'palatino', label: 'Palatino' },
  { value: 'courier', label: 'Courier New' },
] as const;

export interface Appearance {
  theme: (typeof THEMES)[number]['value'];
  accent: (typeof ACCENTS)[number]['value'];
  font: (typeof FONTS)[number]['value'];
}

const DEFAULTS: Appearance = { theme: 'system', accent: 'lavender', font: 'system' };
const LIGHT = '(prefers-color-scheme: light)';

function report(stage: 'read' | 'write', cause: unknown) {
  console.warn('[mitzo] appearance unavailable', {
    stage: `appearance_${stage}`,
    code: 'appearance_unavailable',
    name: (cause as { name?: string } | null)?.name ?? 'UnknownError',
  });
}

/** What this device kept; a value this client does not have is the default. */
function stored(): Appearance {
  const one = <T extends string>(key: string, choices: readonly { value: T }[], fallback: T): T => {
    const kept = localStorage.getItem(`mitzo-${key}`);
    return choices.find((c) => c.value === kept)?.value ?? fallback;
  };
  try {
    return {
      theme: one('theme', THEMES, DEFAULTS.theme),
      accent: one('accent', ACCENTS, DEFAULTS.accent),
      font: one('font', FONTS, DEFAULTS.font),
    };
  } catch (cause) {
    report('read', cause);
    return DEFAULTS;
  }
}

function apply({ theme, accent, font }: Appearance) {
  const page = document.documentElement;
  page.dataset.theme =
    theme === 'system' ? (window.matchMedia(LIGHT).matches ? 'light' : 'dark') : theme;
  page.dataset.accent = accent;
  page.dataset.font = font;
  const meta = document.getElementById('theme-color-meta') as HTMLMetaElement | null;
  const color = getComputedStyle(page).getPropertyValue('--color-bg').trim();
  if (meta && color) meta.content = color;
}

export const useAppearance = create<
  Appearance & {
    /** Whether the last change was kept for the next visit. */
    kept: boolean;
    change: (to: Partial<Appearance>) => void;
    reset: () => void;
  }
>((set, get) => ({
  ...DEFAULTS,
  kept: true,
  change: (to) => {
    const { theme, accent, font } = { ...get(), ...to };
    let kept = true;
    try {
      for (const [key, value] of Object.entries(to)) localStorage.setItem(`mitzo-${key}`, value);
    } catch (cause) {
      kept = false;
      report('write', cause);
    }
    apply({ theme, accent, font });
    set({ theme, accent, font, kept });
  },
  reset: () => get().change(DEFAULTS),
}));

/** Before the first render, so no screen shows in another look first. */
export function initAppearance() {
  const kept = stored();
  useAppearance.setState(kept);
  apply(kept);
  window.matchMedia(LIGHT).addEventListener('change', () => {
    if (useAppearance.getState().theme === 'system') apply(useAppearance.getState());
  });
}
