import { exesForPrettyName, prettyGameName } from './prettyGameName';
import type { CaptureApplication } from './types';

/**
 * Game-icon cache matching. Icons are stored in the config keyed by
 * lowercase exe (`brawlhalla.exe`), but the places that display them
 * work with labels: clip records carry pretty names ("Brawlhalla"),
 * older clips may carry a raw exe or a lowercase fallback ("brave").
 * Every lookup therefore normalises both sides — lowercase, no `.exe`
 * suffix — and also compares pretty names, so "Brawlhalla" finds
 * `brawlhalla.exe` and "Counter-Strike 2" finds `cs2.exe`.
 */
export function normalizeGameKey(name: string): string {
  return name.trim().toLowerCase().replace(/\.exe$/i, '');
}

/** Cached icon for a game label (pretty name or raw exe), if any. */
export function iconForGameLabel(
  icons: Record<string, string> | undefined,
  label: string,
): string | undefined {
  if (!icons) return undefined;
  const wantedKey = normalizeGameKey(label);
  const wantedLabel = label.trim().toLowerCase();
  for (const [exe, icon] of Object.entries(icons)) {
    if (normalizeGameKey(exe) === wantedKey) return icon;
    if (prettyGameName(exe).toLowerCase() === wantedLabel) return icon;
  }
  return undefined;
}

/** A game that may still need its icon extracted. */
export interface GameIconCandidate {
  /** Stable identity for cooldown bookkeeping (normalised exe or label). */
  key: string;
  /** Display label: pretty name, clip game label, or recording target. */
  label: string;
  /** Known executable, when the candidate came from the recorder. */
  exe?: string;
}

/**
 * Find the running application that belongs to a candidate game.
 * Exe identity wins (known exe, the pretty-name inverse map, or the
 * label read as an exe base); then pretty-name equality; then an
 * exact window-title match for games outside the pretty-name map.
 */
export function matchCaptureApp(
  apps: CaptureApplication[],
  candidate: GameIconCandidate,
): CaptureApplication | undefined {
  const labelLower = candidate.label.trim().toLowerCase();
  const prettyLower = prettyGameName(candidate.exe ?? candidate.label).toLowerCase();
  const exeKeys = new Set<string>([
    ...(candidate.exe ? [normalizeGameKey(candidate.exe)] : []),
    ...exesForPrettyName(candidate.label).map(normalizeGameKey),
    normalizeGameKey(candidate.label),
  ]);
  return (
    apps.find((app) => exeKeys.has(normalizeGameKey(app.exe)))
    ?? apps.find((app) => {
      const appPretty = prettyGameName(app.exe).toLowerCase();
      return appPretty === prettyLower || appPretty === labelLower;
    })
    ?? apps.find((app) => {
      const title = app.title.trim().toLowerCase();
      return title === labelLower || title === prettyLower;
    })
  );
}
