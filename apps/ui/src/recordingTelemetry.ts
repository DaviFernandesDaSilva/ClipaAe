import type { ScreenRecordingStatus } from './types';

export function createRecordingTelemetry() {
  let snapshot = { elapsedMs: 0, audioPeaks: [] as number[], observedAt: 0 };
  let state: ScreenRecordingStatus['state'] | undefined;
  const listeners = new Set<() => void>();

  return {
    getSnapshot: () => snapshot,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    update: (recording?: ScreenRecordingStatus) => {
      const elapsedMs = recording?.elapsed_ms ?? 0;
      const audioPeaks = recording?.audio_peaks ?? [];
      if (recording?.state === state && elapsedMs === snapshot.elapsedMs && audioPeaks.length === snapshot.audioPeaks.length
        && audioPeaks.every((peak, index) => peak === snapshot.audioPeaks[index])) return;
      state = recording?.state;
      snapshot = { elapsedMs, audioPeaks, observedAt: performance.now() };
      listeners.forEach(listener => listener());
    },
  };
}

export type RecordingTelemetry = ReturnType<typeof createRecordingTelemetry>;
