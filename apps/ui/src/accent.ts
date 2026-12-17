export const DEFAULT_ACCENT = '#c20114';

export const ACCENT_PRESETS = [
  { value: '#c20114', nameKey: 'accent.red' },
  { value: '#e8590c', nameKey: 'accent.orange' },
  { value: '#e8a10c', nameKey: 'accent.amber' },
  { value: '#2f9e44', nameKey: 'accent.green' },
  { value: '#0ca678', nameKey: 'accent.teal' },
  { value: '#1971c2', nameKey: 'accent.blue' },
  { value: '#7048e8', nameKey: 'accent.violet' },
  { value: '#d6336c', nameKey: 'accent.pink' },
] as const;

export function normalizeAccent(value: string | undefined | null): string {
  return value && /^#[0-9a-fA-F]{6}$/.test(value) ? value.toLowerCase() : DEFAULT_ACCENT;
}

/** Point the CSS accent derivations (--primary, hover, lit) at a colour. */
export function applyAccentColor(value: string | undefined | null) {
  document.documentElement.style.setProperty('--accent-base', normalizeAccent(value));
}
