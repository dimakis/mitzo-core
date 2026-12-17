// Light or dark, from the stored preference or the system's. The appearance
// settings (accent, font) come with the settings screen.

type Theme = 'dark' | 'light' | 'system';

const STORAGE_KEY = 'mitzo-theme';

function stored(): Theme {
  const v = localStorage.getItem(STORAGE_KEY);
  return v === 'dark' || v === 'light' ? v : 'system';
}

function resolve(preference: Theme): 'dark' | 'light' {
  if (preference !== 'system') return preference;
  return window.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
}

function apply(resolved: 'dark' | 'light') {
  document.documentElement.setAttribute('data-theme', resolved);
  const meta = document.getElementById('theme-color-meta') as HTMLMetaElement | null;
  const color = getComputedStyle(document.documentElement).getPropertyValue('--color-bg').trim();
  if (meta && color) meta.content = color;
}

export function initTheme() {
  apply(resolve(stored()));
  window.matchMedia('(prefers-color-scheme: light)').addEventListener('change', () => {
    if (stored() === 'system') apply(resolve('system'));
  });
}
