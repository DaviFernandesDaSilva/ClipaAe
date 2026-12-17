/**
 * Performance estimates for the Settings "Desempenho" tab.
 * `targetBitrateBps` mirrors `target_bitrate` in crates/common/src/lib.rs
 * exactly (sublinear 0.8-power scaling, 6–45 Mbps clamp) so the estimate
 * the user sees is the bitrate the recorder will actually aim for.
 */

export type PerfQuality = 'economy' | 'balanced' | 'high';

const BASE_BPS: Record<PerfQuality, number> = {
  economy: 12_000_000,
  balanced: 20_000_000,
  high: 30_000_000,
};

export function targetBitrateBps(outW: number, outH: number, fps: number, quality: PerfQuality): number {
  const pxPerSec = outW * outH * Math.max(1, fps);
  const basePx = 1920 * 1080 * 60;
  const scaled = BASE_BPS[quality] * Math.pow(pxPerSec / basePx, 0.8);
  return Math.round(Math.min(45_000_000, Math.max(6_000_000, scaled)));
}

export function estimateClipBytes(bitrateBps: number, secs: number): number {
  return (bitrateBps * secs) / 8;
}

/** 16:9 width assumed from a height when no capture is running (even, like the encoder). */
export function assumedWidth(height: number): number {
  return Math.round((height * 16) / 9) & ~1;
}

/** MiB-based, matching Task Manager and the app's published 512 MiB cap. */
export function formatMB(bytes: number, decimalComma = false): string {
  const mb = bytes / 1_048_576;
  const text = mb >= 100 ? String(Math.round(mb)) : mb.toFixed(1).replace(/\.0$/, '');
  return `${decimalComma ? text.replace('.', ',') : text} MB`;
}

export function formatMbps(bps: number, decimalComma = false): string {
  const text = (bps / 1_000_000).toFixed(1);
  return `${decimalComma ? text.replace('.', ',') : text} Mbps`;
}

export function formatSecs(secs: number, decimalComma = false): string {
  const text = secs.toFixed(1);
  return decimalComma ? text.replace('.', ',') : text;
}
