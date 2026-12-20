import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowLeft,
  Check,
  ChevronLeft,
  ChevronRight,
  ClipboardCopy,
  Download,
  FolderOpen,
  Gamepad2,
  Mic,
  Pause,
  Play,
  Scissors,
  SkipBack,
  SkipForward,
  Sparkles,
  Trash2,
  Users,
  Volume1,
  Volume2,
  VolumeX,
  X,
} from 'lucide-react';
import {
  formatBytes,
  formatDateTime,
  formatTimecode,
  getClipAudioTracks,
  getClipWaveforms,
  mediaUrl,
} from '../api';
import type { ClipRecord } from '../types';
import type { ResolvedTheme } from '../theme';
import { CropControls, CropOverlay, DEFAULT_CROP, type CropRect } from './CropControls';
import { TrackMixer } from '../trackMixer';
import { useT, type TranslationKey } from '../i18n';

interface EditorViewProps {
  theme: ResolvedTheme;
  clip: ClipRecord;
  busyAction: string | null;
  exportProgress: number | null;
  onBack: () => void;
  onSaveDetails: (id: string, title: string, tag: string, description: string) => Promise<void>;
  onTrimClip: (
    id: string,
    startSecs: number,
    endSecs: number,
    mutedTracks: boolean[],
    trackVolumes: number[],
  ) => Promise<void>;
  onExportVertical: (
    id: string,
    blurBg: boolean,
    startSecs: number | null,
    endSecs: number | null,
    mutedTracks: boolean[],
    trackVolumes: number[],
    crop?: CropRect,
  ) => Promise<void>;
  onCopyClip: (
    id: string,
    startSecs: number,
    endSecs: number,
    mutedTracks: boolean[],
    trackVolumes: number[],
  ) => Promise<boolean>;
  onRevealClip: (path: string) => Promise<void>;
  onDeleteClip: (clip: ClipRecord) => Promise<void>;
}

const TRACK_META = [
  { labelKey: 'editor.trackGame', color: 'var(--game-track)', icon: Gamepad2 },
  { labelKey: 'editor.trackChat', color: 'var(--chat-track)', icon: Users },
  { labelKey: 'editor.trackMic', color: 'var(--mic-track)', icon: Mic },
] as const;

// Peaks are linear sample amplitudes. Drawn linearly, quiet sources such as a
// microphone picking up background speech (-30 to -40 dBFS, i.e. 0.01-0.03)
// fall under the minimum bar height and look identical to silence. Map them
// to a decibel scale instead, as audio editors do: WAVEFORM_FLOOR_DB and below
// is flat, 0 dBFS is full height.
const WAVEFORM_FLOOR_DB = -54;

function peakToDisplay(peak: number): number {
  if (!(peak > 0)) return 0;
  const db = 20 * Math.log10(Math.min(1, peak));
  return Math.max(0, Math.min(1, 1 - db / WAVEFORM_FLOOR_DB));
}

interface WaveformCanvasProps {
  theme: ResolvedTheme;
  peaks: number[];
  color: string;
  muted: boolean;
  volume: number;
  trimStartRatio: number;
  trimEndRatio: number;
}

function WaveformCanvas({
  theme,
  peaks,
  color,
  muted,
  volume,
  trimStartRatio,
  trimEndRatio,
}: WaveformCanvasProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [size, setSize] = useState<{ w: number; h: number }>({ w: 600, h: 36 });

  useEffect(() => {
    const el = canvasRef.current;
    if (!el) return;
    const ro = new ResizeObserver((entries) => {
      for (const e of entries) {
        const w = Math.max(60, Math.floor(e.contentRect.width));
        const h = Math.max(20, Math.floor(e.contentRect.height));
        setSize({ w, h });
      }
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const dpr = window.devicePixelRatio || 1;
    canvas.width = Math.floor(size.w * dpr);
    canvas.height = Math.floor(size.h * dpr);
    const ctx = canvas.getContext('2d');
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, size.w, size.h);

    const cy = size.h / 2;
    const palette = getComputedStyle(canvas);
    const trackColor = palette.getPropertyValue(color.slice(4, -1)).trim();
    ctx.strokeStyle = palette.getPropertyValue('--waveform-grid').trim();
    ctx.lineWidth = 1;
    for (let gx = 40; gx < size.w; gx += 40) {
      ctx.beginPath();
      ctx.moveTo(gx, 0);
      ctx.lineTo(gx, size.h);
      ctx.stroke();
    }
    ctx.strokeStyle = palette.getPropertyValue('--waveform-line').trim();
    ctx.beginPath();
    ctx.moveTo(0, cy);
    ctx.lineTo(size.w, cy);
    ctx.stroke();

    const data = peaks.length ? peaks : Array.from({ length: 120 }, () => 0.04);
    const step = size.w / data.length;
    const barW = Math.max(1.5, step * 0.68);
    const maxAmp = (size.h - 6) * 0.48;

    const effectiveMuted = muted || volume <= 0.001;
    const fill = effectiveMuted ? palette.getPropertyValue('--ink-dim').trim() : trackColor;

    for (let i = 0; i < data.length; i++) {
      const ratio = (i + 0.5) / data.length;
      const inTrim = ratio >= trimStartRatio && ratio <= trimEndRatio;
      const scaled = effectiveMuted ? data[i] : data[i] * volume;
      const amp = Math.max(0.04, peakToDisplay(scaled)) * maxAmp;
      const x = i * step + (step - barW) * 0.5;

      ctx.globalAlpha = effectiveMuted ? 0.55 : inTrim ? 0.92 : 0.22;
      ctx.fillStyle = fill;
      ctx.fillRect(x, cy - amp, barW, amp * 2);
    }
    ctx.globalAlpha = 1;
  }, [peaks, color, muted, volume, trimStartRatio, trimEndRatio, size, theme]);

  return <canvas ref={canvasRef} className="waveform-canvas" />;
}

export function EditorView({
  theme,
  clip,
  busyAction,
  exportProgress,
  onBack,
  onSaveDetails,
  onTrimClip,
  onExportVertical,
  onCopyClip,
  onRevealClip,
  onDeleteClip,
}: EditorViewProps) {
  const t = useT();
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const mixerRef = useRef<TrackMixer | null>(null);
  const lastResync = useRef(-Infinity);
  const videoBuffering = useRef(false);
  const awaitingPlaying = useRef(false);
  const videoLaneRef = useRef<HTMLDivElement | null>(null);

  const initialDur = Math.max(0.2, clip.duration_ms / 1000);
  const [duration, setDuration] = useState<number>(initialDur);
  const [currentTime, setCurrentTime] = useState<number>(0);
  const [playing, setPlaying] = useState<boolean>(false);
  const [volume, setVolume] = useState<number>(0.85);
  const [trimStart, setTrimStart] = useState<number>(0);
  const [trimEnd, setTrimEnd] = useState<number>(initialDur);

  const [mutedTracks, setMutedTracks] = useState<boolean[]>([false, false, false]);
  const [trackVolumes, setTrackVolumes] = useState<number[]>([1, 1, 1]);
  const [waveforms, setWaveforms] = useState<number[][]>([]);
  const [mixerTracks, setMixerTracks] = useState<number>(0);
  const [audioLoading, setAudioLoading] = useState(clip.audio_tracks > 1);
  const [playbackError, setPlaybackError] = useState<string | null>(null);

  const [canvasMode, setCanvasMode] = useState<'original' | '9:16' | 'custom'>('original');
  const [crop, setCrop] = useState<CropRect>(DEFAULT_CROP);
  const [blurBg, setBlurBg] = useState<boolean>(true);
  const [title, setTitle] = useState<string>(clip.title);
  const [tag, setTag] = useState<string>(clip.tag);
  const [description, setDescription] = useState<string>(clip.description);
  const [detailsSaved, setDetailsSaved] = useState<boolean>(false);
  const [copiedFeedback, setCopiedFeedback] = useState<boolean>(false);
  const [confirmDelete, setConfirmDelete] = useState<boolean>(false);

  const dragRef = useRef<'start' | 'end' | 'scrub' | null>(null);

  useEffect(() => {
    const dur = Math.max(0.2, clip.duration_ms / 1000);
    setDuration(dur);
    setCurrentTime(0);
    setPlaying(false);
    setTrimStart(0);
    setTrimEnd(dur);
    setMutedTracks([false, false, false]);
    setTrackVolumes([1, 1, 1]);
    setTitle(clip.title);
    setTag(clip.tag);
    setDescription(clip.description);
    setDetailsSaved(false);
    setCopiedFeedback(false);
    setConfirmDelete(false);
    setCrop(DEFAULT_CROP);
    setCanvasMode('original');
    setWaveforms([]);
    setMixerTracks(0);
    setAudioLoading(clip.audio_tracks > 1);
    setPlaybackError(null);
    lastResync.current = -Infinity;
    videoBuffering.current = false;
    awaitingPlaying.current = false;

    let cancelled = false;
    const abort = new AbortController();
    let mixer: TrackMixer | null = null;
    getClipWaveforms(clip.id)
      .then((wf) => {
        if (!cancelled) setWaveforms(wf);
      })
      .catch(() => {});
    getClipAudioTracks(clip.id)
      .then(async (paths) => {
        if (cancelled || paths.length < 2) return;
        mixer = new TrackMixer();
        await mixer.load(paths.map(mediaUrl), abort.signal);
        if (cancelled) return;
        mixerRef.current = mixer;
        setMixerTracks(mixer.trackCount);
      })
      .catch(() => {
        if (cancelled) return;
        mixer?.dispose();
        mixer = null;
        setPlaybackError('editor.audioTracksFailed');
      })
      .finally(() => {
        if (!cancelled) setAudioLoading(false);
      });

    return () => {
      cancelled = true;
      abort.abort();
      mixer?.dispose();
      if (mixerRef.current === mixer) mixerRef.current = null;
    };
  }, [clip.id]);

  const multiTrackAudioActive = mixerTracks >= 2;

  const stopAudio = useCallback(() => {
    mixerRef.current?.stop();
  }, []);

  const handlePlaybackError = useCallback((error: unknown) => {
    // Pause/seek can cancel an outstanding play request during normal transport.
    if (error instanceof DOMException && error.name === 'AbortError') return;
    setPlaybackError('editor.playbackFailed');
    videoRef.current?.pause();
    stopAudio();
  }, [stopAudio]);

  const applyAudioMix = useCallback(() => {
    const v = videoRef.current;
    if (!v) return;
    if (!multiTrackAudioActive) {
      const t0Vol = Math.max(0, Math.min(1, trackVolumes[0] ?? 1));
      v.muted = Boolean(mutedTracks[0]) || t0Vol <= 0.001;
      v.volume = Math.max(0, Math.min(1, volume * t0Vol));
      return;
    }
    v.muted = true;
    mixerRef.current?.setGains(Array.from({ length: mixerTracks }, (_, i) => {
      // The microphone track (index 2) may boost up to 200% so clips
      // recorded before capture gain existed can be fixed here.
      const cap = i === 2 ? 2 : 1;
      const tVol = Math.max(0, Math.min(cap, trackVolumes[i] ?? 1));
      return mutedTracks[i] ? 0 : volume * tVol;
    }));
  }, [multiTrackAudioActive, mixerTracks, mutedTracks, trackVolumes, volume]);

  // The video is the transport master. The mixer starts at the video position
  // whenever the video is actually advancing and stops whenever it is not.
  // Drift is corrected by restarting the decoded buffers (instant, no decode)
  // rather than seeking media elements or changing their playback rate.
  const followVideo = useCallback(() => {
    const v = videoRef.current;
    const mixer = mixerRef.current;
    if (!v || !mixer || !multiTrackAudioActive) return;
    const shouldPlay = !v.paused && !v.ended && !v.seeking
      && !videoBuffering.current && !awaitingPlaying.current;
    if (!shouldPlay) {
      if (mixer.playing) mixer.stop();
      return;
    }
    const now = performance.now();
    if (!mixer.playing
      || (Math.abs(mixer.position - v.currentTime) > 0.12 && now - lastResync.current >= 500)) {
      mixer.start(v.currentTime);
      lastResync.current = now;
    }
  }, [multiTrackAudioActive]);

  useEffect(() => {
    applyAudioMix();
  }, [applyAudioMix]);

  useEffect(() => {
    followVideo();
  }, [followVideo]);

  useEffect(() => {
    const video = videoRef.current;
    return () => video?.pause();
  }, [clip.id]);

  useEffect(() => {
    if (!playing) return;
    let raf = 0;
    const tick = () => {
      const v = videoRef.current;
      if (v) {
        setCurrentTime(v.currentTime);
        followVideo();
      }
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, [playing, followVideo]);

  const seekTo = useCallback(
    (secs: number) => {
      const v = videoRef.current;
      if (!v) return;
      const clamped = Math.max(0, Math.min(duration, secs));
      v.currentTime = clamped;
      setCurrentTime(clamped);
    },
    [duration],
  );

  const togglePlay = useCallback(() => {
    const v = videoRef.current;
    if (!v || audioLoading) return;
    if (v.paused) {
      setPlaybackError(null);
      // The video clock does not advance between play() and its 'playing'
      // event. Hold the mixer until then so it does not start early and then
      // restart on the first drift check (an audible repeat at Play).
      videoBuffering.current = false;
      awaitingPlaying.current = true;
      if (v.currentTime >= duration - 0.05) {
        seekTo(trimStart);
      }
      applyAudioMix();
      // WebKit only lets an AudioContext make sound once it is resumed inside a
      // user gesture, so unlock it here before any promise boundary.
      mixerRef.current?.unlock();
      v.play().catch(handlePlaybackError);
    } else {
      v.pause();
      stopAudio();
    }
  }, [applyAudioMix, audioLoading, duration, handlePlaybackError, seekTo, stopAudio, trimStart]);

  // Editor keyboard shortcuts
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement | null;
      if (el?.closest('dialog') || document.querySelector('dialog[open]')) return;
      const isRange = el instanceof HTMLInputElement && el.type === 'range';
      if (
        el &&
        !isRange &&
        (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT')
      ) {
        return;
      }
      if (isRange && (e.code === 'ArrowLeft' || e.code === 'ArrowRight')) {
        return;
      }
      if (e.code === 'Space') {
        e.preventDefault();
        togglePlay();
      } else if (e.code === 'ArrowLeft') {
        e.preventDefault();
        const step = 1 / Math.max(15, clip.fps || 60);
        seekTo(currentTime - (e.shiftKey ? 1 : step));
      } else if (e.code === 'ArrowRight') {
        e.preventDefault();
        const step = 1 / Math.max(15, clip.fps || 60);
        seekTo(currentTime + (e.shiftKey ? 1 : step));
      } else if (e.key === 'i' || e.key === 'I') {
        setTrimStart(Math.min(currentTime, trimEnd - 0.15));
      } else if (e.key === 'o' || e.key === 'O') {
        setTrimEnd(Math.max(currentTime, trimStart + 0.15));
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [togglePlay, seekTo, currentTime, clip.fps, trimStart, trimEnd]);

  // Timeline drag handlers
  useEffect(() => {
    const onMove = (e: PointerEvent) => {
      const kind = dragRef.current;
      const lane = videoLaneRef.current;
      if (!kind || !lane) return;
      const rect = lane.getBoundingClientRect();
      const ratio = Math.max(0, Math.min(1, (e.clientX - rect.left) / Math.max(1, rect.width)));
      const t = ratio * duration;
      if (kind === 'start') {
        const next = Math.min(t, trimEnd - 0.15);
        setTrimStart(next);
        seekTo(next);
      } else if (kind === 'end') {
        const next = Math.max(t, trimStart + 0.15);
        setTrimEnd(next);
        seekTo(next);
      } else {
        seekTo(t);
      }
    };
    const onUp = () => {
      dragRef.current = null;
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
    return () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
    };
  }, [duration, trimStart, trimEnd, seekTo]);

  const startScrub = (e: React.PointerEvent<HTMLDivElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    const ratio = Math.max(0, Math.min(1, (e.clientX - rect.left) / Math.max(1, rect.width)));
    dragRef.current = 'scrub';
    seekTo(ratio * duration);
  };

  const trackCount = Math.max(1, Math.min(3, clip.audio_tracks || 1));
  // Monitor captures record the whole system output on track 0, not
  // the isolated game. Clips saved before the routing metadata
  // existed keep the historical Game label.
  const primaryIsSystem = clip.audio_meta?.tracks.find((track) => track.i === 0)?.role === 'system';
  // The "Discord is inside the System track" warning is only true
  // when capture proved the primary carried the chat. With separate
  // outputs (or no proof), zeroing Chat does remove the Discord, so
  // the warning stays off. Clips without routing metadata never
  // warn: nothing is inferred for them.
  const primaryContainsChat = clip.audio_meta?.primary_contains_chat === true;
  // Recorded with the chat track suppressed by the full-screen rule:
  // the clip metadata says so explicitly, so the Chat lane renders
  // disabled with the reason instead of looking like a silent track
  // the user should be able to turn up. Clips without metadata (or
  // suppressed for another reason) keep the normal controls.
  const chatOffFullscreen = clip.audio_meta?.tracks.some(
    (track) => track.i === 1 && track.role === 'chat' && track.suppressed
      && track.reason === 'chat_off_fullscreen_monitor',
  ) === true;
  const visibleTracks = useMemo(
    () => Array.from({ length: trackCount }, (_, idx) => idx),
    [trackCount],
  );
  const trimStartPct = (trimStart / duration) * 100;
  const trimEndPct = (trimEnd / duration) * 100;
  const playheadPct = Math.max(0, Math.min(100, (currentTime / duration) * 100));
  const trimmedSpan = Math.max(0, trimEnd - trimStart);
  const hasAudioMixChange = visibleTracks.some(
    (idx) => !(idx === 1 && chatOffFullscreen)
      && (Boolean(mutedTracks[idx]) || Math.abs((trackVolumes[idx] ?? 1) - 1) > 0.005),
  );
  const hasTrimChange = trimStart > 0.05 || trimEnd < duration - 0.05 || hasAudioMixChange;

  const toggleTrackMute = (idx: number) => {
    const isMuted = Boolean(mutedTracks[idx]);
    const curVol = trackVolumes[idx] ?? 1;
    if (isMuted) {
      setMutedTracks((prev) => prev.map((m, i) => (i === idx ? false : m)));
      if (curVol <= 0.001) {
        setTrackVolumes((prev) => prev.map((v, i) => (i === idx ? 1 : v)));
      }
    } else if (curVol <= 0.001) {
      setTrackVolumes((prev) => prev.map((v, i) => (i === idx ? 1 : v)));
    } else {
      setMutedTracks((prev) => prev.map((m, i) => (i === idx ? true : m)));
    }
  };

  const setTrackVolume = (idx: number, nextVol: number) => {
    const clamped = Math.max(0, Math.min(idx === 2 ? 2 : 1, nextVol));
    setTrackVolumes((prev) => prev.map((v, i) => (i === idx ? clamped : v)));
    if (clamped > 0.001 && mutedTracks[idx]) {
      setMutedTracks((prev) => prev.map((m, i) => (i === idx ? false : m)));
    }
  };

  const handleSaveDetails = async () => {
    try {
      await onSaveDetails(clip.id, title, tag, description);
    } catch {
      // The error toast already explains the failure; the button
      // must keep saying "Save Details", not "Saved Details".
      return;
    }
    setDetailsSaved(true);
    window.setTimeout(() => setDetailsSaved(false), 1600);
  };

  const handleCopy = async () => {
    setCopiedFeedback(false);
    const copied = await onCopyClip(
      clip.id, trimStart, trimEnd,
      mutedTracks.slice(0, trackCount), trackVolumes.slice(0, trackCount),
    );
    if (copied) {
      setCopiedFeedback(true);
      window.setTimeout(() => setCopiedFeedback(false), 1800);
    }
  };

  const handleSafeDelete = async () => {
    const v = videoRef.current;
    if (v) {
      v.pause();
      v.removeAttribute('src');
      v.load();
    }
    mixerRef.current?.stop();
    await onDeleteClip(clip);
  };

  const frameStep = 1 / Math.max(15, clip.fps || 60);

  const rulerTicks = useMemo(() => {
    const dur = Math.max(0.5, duration);
    let majorStep = 10;
    let minorStep = 2;
    if (dur <= 12) {
      majorStep = 2;
      minorStep = 0.5;
    } else if (dur <= 35) {
      majorStep = 5;
      minorStep = 1;
    } else if (dur <= 90) {
      majorStep = 10;
      minorStep = 2;
    } else {
      majorStep = 30;
      minorStep = 5;
    }
    const ticks: { pct: number; major: boolean; label?: string }[] = [];
    const count = Math.floor(dur / minorStep);
    for (let i = 0; i <= count; i++) {
      const t = +(i * minorStep).toFixed(3);
      const pct = (t / dur) * 100;
      if (pct > 98.5) continue;
      const rem = t % majorStep;
      const isMajor = Math.abs(rem) < 0.01 || Math.abs(rem - majorStep) < 0.01;
      let label: string | undefined;
      if (isMajor) {
        const totalSec = Math.round(t);
        const m = Math.floor(totalSec / 60);
        const s = totalSec % 60;
        label = `${m}:${String(s).padStart(2, '0')}`;
      }
      ticks.push({ pct, major: isMajor, label });
    }
    return ticks;
  }, [duration]);

  return (
    <div className="editor-shell">
      <div className="editor-meta-bar">
        <div className="editor-meta-left">
          <button className="btn-ghost" onClick={onBack}>
            <ArrowLeft size={15} />
            {t('library.allReplays')}
          </button>
          <span className="editor-divider" aria-hidden="true" />
          <span style={{ fontWeight: 700 }}>{clip.game}</span>
          <span className="mono" style={{ color: 'var(--ink-engraved)', fontSize: 11 }}>
            {formatDateTime(clip.created_at)}
          </span>
          <span className="meta-chip mono">
            {clip.width}×{clip.height} · {Math.round(clip.fps)}fps · {formatBytes(clip.size_bytes)}
          </span>
        </div>

        <div className="editor-meta-right">
          <button
            className="path-link mono"
            onClick={() => onRevealClip(clip.path)}
            title={t('editor.showInFolderPath', { path: clip.path })}
          >
            {clip.path}
          </button>
          <button className="btn-icon" onClick={onBack} title={t('editor.closeEditor')}>
            <X size={15} />
          </button>
        </div>
      </div>

      {playbackError && <p className="playback-error" role="alert">{t(playbackError as TranslationKey)}</p>}

      <div className="editor-stage-split">
        <section className="video-stage">
          <div className="monitor-chassis">
            <div className="video-frame-box">
              <video
                ref={videoRef}
                src={mediaUrl(clip.path)}
                preload="auto"
                playsInline
                onClick={togglePlay}
                onLoadedMetadata={(e) => {
                  const vd = e.currentTarget.duration;
                  if (Number.isFinite(vd) && vd > 0) {
                    setDuration(vd);
                    setTrimEnd((cur) => (cur === initialDur ? vd : Math.min(cur, vd)));
                  }
                }}
                onPlay={() => {
                  setPlaying(true);
                }}
                onPlaying={() => {
                  videoBuffering.current = false;
                  awaitingPlaying.current = false;
                  followVideo();
                }}
                onWaiting={() => {
                  videoBuffering.current = true;
                  stopAudio();
                }}
                onSeeking={() => {
                  videoBuffering.current = true;
                  stopAudio();
                }}
                onPause={() => {
                  setPlaying(false);
                  stopAudio();
                }}
                onEnded={() => {
                  setPlaying(false);
                  stopAudio();
                }}
                onSeeked={() => {
                  videoBuffering.current = false;
                  followVideo();
                }}
                onError={() => handlePlaybackError(videoRef.current?.error)}
              />

              {canvasMode === '9:16' && (
                <div className="vertical-overlay-guide">
                  <div className="vertical-crop-window">
                    <span className="vertical-crop-badge">
                      {blurBg ? t('editor.verticalBadgeBlurred') : t('editor.verticalBadgeCrop')}
                    </span>
                  </div>
                </div>
              )}
              {canvasMode === 'custom' && <CropOverlay crop={crop} onChange={setCrop} aspect={clip.width / Math.max(1, clip.height)} />}
            </div>
            <div className="monitor-chin mono">
              <span className="monitor-tally">
                <span className={`monitor-tally-led ${playing ? 'playing' : ''}`} />
                {clip.title}
              </span>
              <span>
                {clip.width}×{clip.height} · {Math.round(clip.fps)} FPS
              </span>
            </div>
          </div>
        </section>

        <aside className="inspector-pane">
          <div className="inspector-section">
            <span className="inspector-label">{t('editor.exportFormat')}</span>
            <div className="canvas-toggle">
              <button
                className={`canvas-btn ${canvasMode === 'original' ? 'active' : ''}`}
                aria-pressed={canvasMode === 'original'}
                onClick={() => setCanvasMode('original')}
              >
                {t('editor.original')}
              </button>
              <button
                className={`canvas-btn ${canvasMode === '9:16' ? 'active' : ''}`}
                aria-pressed={canvasMode === '9:16'}
                onClick={() => setCanvasMode('9:16')}
              >
                {t('editor.vertical916')}
              </button>
              <button className={`canvas-btn ${canvasMode === 'custom' ? 'active' : ''}`} aria-pressed={canvasMode === 'custom'} onClick={() => setCanvasMode('custom')}>{t('editor.custom')}</button>
            </div>
            {canvasMode === 'custom' && <>
              <CropControls crop={crop} onChange={setCrop} width={clip.width} height={clip.height} />
              <button className="btn-primary" disabled={Boolean(busyAction)} onClick={() => onExportVertical(clip.id, false, trimStart, trimEnd, mutedTracks.slice(0, trackCount), trackVolumes.slice(0, trackCount), crop)}><Download size={14} />{busyAction === 'export916' ? `${t('editor.exporting')} ${exportProgress ?? 0}%` : t('editor.exportCropped')}</button>
            </>}

            {canvasMode === '9:16' && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 8, marginTop: 4 }}>
                <div className="canvas-toggle">
                  <button
                    className={`canvas-btn ${blurBg ? 'active' : ''}`}
                    style={{ height: 30, fontSize: 12 }}
                    onClick={() => setBlurBg(true)}
                  >
                    {t('editor.blurredBg')}
                  </button>
                  <button
                    className={`canvas-btn ${!blurBg ? 'active' : ''}`}
                    style={{ height: 30, fontSize: 12 }}
                    onClick={() => setBlurBg(false)}
                  >
                    {t('editor.centerCrop')}
                  </button>
                </div>
                <button
                  className="btn-primary"
                  disabled={Boolean(busyAction)}
                  onClick={() =>
                    onExportVertical(
                      clip.id,
                      blurBg,
                      trimStart,
                      trimEnd,
                      mutedTracks.slice(0, trackCount),
                      trackVolumes.slice(0, trackCount),
                    )
                  }
                >
                  <Download size={14} />
                  {busyAction === 'export916' ? `${t('editor.exporting916')} ${exportProgress ?? 0}%` : t('editor.export916')}
                </button>
              </div>
            )}
          </div>

          <div className="inspector-section">
            <span className="inspector-label">{t('editor.clipDetails')}</span>
            <div className="field-group">
              <label htmlFor="clip-title">{t('editor.title')}</label>
              <input
                type="text" id="clip-title"
                value={title}
                onChange={(e) => setTitle(e.target.value)}
                onBlur={handleSaveDetails}
              />
            </div>

            <div className="field-group">
              <label htmlFor="clip-tag">{t('editor.tag')}</label>
              <input
                type="text"
                id="clip-tag" placeholder={t('editor.tagPlaceholder')}
                value={tag}
                onChange={(e) => setTag(e.target.value)}
                onBlur={handleSaveDetails}
              />
            </div>

            <div className="field-group">
              <label htmlFor="clip-notes">{t('editor.notes')}</label>
              <textarea
                rows={2} id="clip-notes"
                placeholder={t('editor.notesPlaceholder')}
                value={description}
                onChange={(e) => setDescription(e.target.value)}
                onBlur={handleSaveDetails}
              />
            </div>

            <button className="btn-secondary" onClick={handleSaveDetails}>
              {detailsSaved ? <Check size={14} /> : <Sparkles size={14} />}
              {detailsSaved ? t('editor.savedDetails') : t('editor.saveDetails')}
            </button>
          </div>

          <div className="inspector-section" style={{ marginTop: 'auto' }}>
            <span className="inspector-label">{t('editor.clipFile')}</span>
            <button className="btn-secondary" onClick={() => onRevealClip(clip.path)}>
              <FolderOpen size={14} />
              {t('editor.showInFolder')}
            </button>
            {confirmDelete ? (
              <div style={{ display: 'flex', gap: 6 }}>
                <button
                  className="btn-secondary"
                  style={{ flex: 1 }}
                  onClick={() => setConfirmDelete(false)}
                >
                  {t('common.cancel')}
                </button>
                <button
                  className="btn-danger"
                  style={{ flex: 1 }}
                  onClick={handleSafeDelete}
                >
                  {t('editor.confirmDelete')}
                </button>
              </div>
            ) : (
              <button className="btn-danger" onClick={() => setConfirmDelete(true)}>
                <Trash2 size={14} />
                {t('editor.deleteClip')}
              </button>
            )}
          </div>
        </aside>
      </div>

      <section className="timeline-deck">
        <div className="transport-bar">
          <div className="transport-left">
            <button
              className="btn-icon"
              onClick={() => seekTo(trimStart)}
              title={t('editor.jumpTrimStart')}
            >
              <SkipBack size={14} />
            </button>
            <button
              className="btn-icon"
              onClick={() => seekTo(currentTime - frameStep)}
              title={t('editor.prevFrame')}
            >
              <ChevronLeft size={15} />
            </button>
            <div className="play-btn-collar">
              <button
                className="play-btn"
                onClick={togglePlay}
                title={t('editor.playPause')}
                disabled={audioLoading}
              >
                {playing ? (
                  <Pause size={15} fill="currentColor" />
                ) : (
                  <Play size={15} fill="currentColor" style={{ marginLeft: 2 }} />
                )}
              </button>
            </div>
            <button
              className="btn-icon"
              onClick={() => seekTo(currentTime + frameStep)}
              title={t('editor.nextFrame')}
            >
              <ChevronRight size={15} />
            </button>
            <button
              className="btn-icon"
              onClick={() => seekTo(trimEnd)}
              title={t('editor.jumpTrimEnd')}
            >
              <SkipForward size={14} />
            </button>

            <span className="timecode-lcd mono">
              {formatTimecode(currentTime)}{' '}
              <span className="total">/ {formatTimecode(duration)}</span>
            </span>

            <div className="volume-wrap" title={t('editor.masterVolume', { percent: Math.round(volume * 100) })}>
              <Volume2 size={14} />
              <input
                type="range"
                min={0}
                max={1}
                step={0.02}
                value={volume}
                onChange={(e) => setVolume(Number(e.target.value))}
                aria-label={t('editor.previewVolume')}
              />
            </div>

            <span className="meta-chip mono" title={t('editor.selectedTrimRange')}>
              {t('editor.trimRange', { start: formatTimecode(trimStart), end: formatTimecode(trimEnd), seconds: trimmedSpan.toFixed(1) })}
            </span>
          </div>

          <div className="transport-right">
            <button
              className="btn-secondary"
              disabled={!hasTrimChange || Boolean(busyAction)}
              onClick={() =>
                onTrimClip(
                  clip.id,
                  trimStart,
                  trimEnd,
                  mutedTracks.slice(0, trackCount),
                  trackVolumes.slice(0, trackCount),
                )
              }
              title={t('editor.saveTrimTitle')}
            >
              <Scissors size={14} />
              {busyAction === 'trim' ? `${t('editor.trimming')} ${exportProgress ?? 0}%` : t('editor.saveTrim')}
            </button>

            <button
              className="btn-primary"
              disabled={Boolean(busyAction)}
              onClick={handleCopy}
              title={t('editor.shareClipTitle')}
            >
              {copiedFeedback ? <Check size={14} /> : <ClipboardCopy size={14} />}
              {busyAction === 'share' ? `${t('editor.preparingShare')} ${exportProgress ?? 0}%` : copiedFeedback ? t('editor.copiedClipboard') : t('editor.shareClip')}
            </button>
          </div>
        </div>

        {(busyAction === 'trim' || busyAction === 'share' || busyAction === 'export916') && (
          <div
            className="export-progress"
            role="progressbar"
            aria-label={t('editor.exportProgress')}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={exportProgress ?? 0}
          >
            <div
              className="export-progress-fill"
              style={{ width: `${exportProgress ?? 0}%` }}
            />
            <span className="export-progress-label">{exportProgress ?? 0}%</span>
          </div>
        )}

        <div className="tracks-board">
          {/* Ruler and lanes share one horizontal coordinate system. */}
          <div className="timeline-ruler-row">
            <div className="timeline-ruler-spacer">{t('editor.timeline')}</div>
            <div className="timeline-ruler" onPointerDown={startScrub} title={t('editor.scrubTitle')}>
              {rulerTicks.map((tk, idx) => (
                <div key={idx}>
                  <span
                    className={`ruler-tick ${tk.major ? 'major' : 'minor'}`}
                    style={{ left: `${tk.pct}%` }}
                  />
                  {tk.label && (
                    <span className="ruler-label mono" style={{ left: `${tk.pct}%` }}>
                      {tk.label}
                    </span>
                  )}
                </div>
              ))}
            </div>
          </div>

          {/* Video Track + Trim Brackets */}
          <div className="track-row video-lane">
            <div className="track-label-col">
              <span className="track-name">
                <span className="track-swatch" style={{ background: 'var(--game-track)' }} />
                {t('editor.videoTrack', { fps: Math.round(clip.fps) })}
              </span>
              <span className="mono" style={{ fontSize: 10, color: 'var(--ink-engraved)' }}>
                {clip.height}p
              </span>
            </div>

            <div
              ref={videoLaneRef}
              className="track-lane"
              onPointerDown={startScrub}
              title={t('editor.trimHandlesTitle')}
            >
              <div className="trim-mask">
                <div className="trim-dim-left" style={{ left: 0, width: `${trimStartPct}%` }} />
                <div
                  className="trim-selection-box"
                  style={{ left: `${trimStartPct}%`, width: `${trimEndPct - trimStartPct}%` }}
                />
                <div
                  className="trim-dim-right"
                  style={{ left: `${trimEndPct}%`, width: `${100 - trimEndPct}%` }}
                />
              </div>

              <div
                className="trim-handle"
                style={{ left: `${trimStartPct}%` }}
                onPointerDown={(e) => {
                  e.stopPropagation();
                  dragRef.current = 'start';
                }}
                title={t('editor.dragTrimStart')}
              />
              <div
                className="trim-handle"
                style={{ left: `${trimEndPct}%` }}
                onPointerDown={(e) => {
                  e.stopPropagation();
                  dragRef.current = 'end';
                }}
                title={t('editor.dragTrimEnd')}
              />

              <div className="playhead-line" style={{ left: `${playheadPct}%` }} />
            </div>
          </div>

          {/* Audio Tracks with Waveforms, Per-Track Volume & Mute */}
          {visibleTracks.map((idx) => {
            const meta = trackCount === 1
              ? { ...TRACK_META[0], labelKey: 'editor.trackAudio' as const, icon: Volume2 }
              : idx === 0 && primaryIsSystem
                ? { ...TRACK_META[0], labelKey: 'editor.trackSystem' as const, icon: Volume2 }
                : TRACK_META[idx];
            const Icon = meta.icon;
            const trackDisabled = idx === 1 && chatOffFullscreen;
            const isMuted = Boolean(mutedTracks[idx]);
            const trackVol = trackVolumes[idx] ?? 1;
            const volPct = Math.round(trackVol * 100);
            const isEffectivelyMuted = isMuted || trackVol <= 0.001;
            const sliderStyle = {
              '--track-color': isEffectivelyMuted ? 'var(--ink-dim)' : meta.color,
              '--volume-pct': `${(trackVol / (idx === 2 ? 2 : 1)) * 100}%`,
            } as React.CSSProperties;

            return (
              <div className={`track-row ${trackDisabled ? 'track-disabled' : ''}`} key={meta.labelKey}>
                <div className="track-label-col audio-track-controls">
                  <div className="track-header-top">
                    <span className="track-name">
                      <span
                        className="track-swatch"
                        style={{ background: trackDisabled ? 'var(--ink-dim)' : meta.color, color: trackDisabled ? 'var(--ink-dim)' : meta.color }}
                      />
                      <Icon size={12} color={trackDisabled ? 'var(--ink-dim)' : meta.color} />
                      {t(meta.labelKey)}
                    </span>
                    <button
                      type="button"
                      className={`mute-toggle ${isEffectivelyMuted || trackDisabled ? 'muted' : ''}`}
                      onClick={() => toggleTrackMute(idx)}
                      disabled={trackDisabled}
                      title={trackDisabled ? t('editor.chatOffFullscreenNote') : t(isEffectivelyMuted ? 'editor.unmuteTrack' : 'editor.muteTrack', { track: t(meta.labelKey) })}
                      aria-label={trackDisabled ? t('editor.chatOffFullscreenBadge') : t(isEffectivelyMuted ? 'editor.unmuteTrack' : 'editor.muteTrack', { track: t(meta.labelKey) })}
                    >
                      {isEffectivelyMuted ? (
                        <VolumeX size={11} />
                      ) : trackVol < 0.5 ? (
                        <Volume1 size={11} />
                      ) : (
                        <Volume2 size={11} />
                      )}
                    </button>
                  </div>

                  <div className="track-volume-row">
                    <input
                      type="range"
                      className="track-volume-slider"
                      min={0}
                      max={idx === 2 ? 2 : 1}
                      step={0.01}
                      value={trackVol}
                      style={sliderStyle}
                      disabled={trackDisabled}
                      onChange={(e) => setTrackVolume(idx, Number(e.target.value))}
                      onDoubleClick={() => setTrackVolume(idx, 1)}
                      title={trackDisabled ? t('editor.chatOffFullscreenNote') : t('editor.trackVolumeTitle', { track: t(meta.labelKey), percent: volPct })}
                      aria-label={t('editor.trackVolume', { track: t(meta.labelKey) })}
                    />
                    <span
                      className={`track-volume-pct mono ${isEffectivelyMuted || trackDisabled ? 'muted' : ''}`}
                      title={trackDisabled ? t('editor.chatOffFullscreenNote') : isMuted ? t('editor.mutedPercent', { percent: volPct }) : `${volPct}%`}
                    >
                      {trackDisabled ? t('editor.chatOffFullscreenBadge') : isMuted ? t('editor.mutedBadge') : `${volPct}%`}
                    </span>
                  </div>
                </div>

                <div className="track-lane" onPointerDown={startScrub}>
                  <WaveformCanvas
                    theme={theme}
                    peaks={waveforms[idx] ?? []}
                    color={trackDisabled ? 'var(--ink-dim)' : meta.color}
                    muted={isMuted || trackDisabled}
                    volume={trackVol}
                    trimStartRatio={trimStart / duration}
                    trimEndRatio={trimEnd / duration}
                  />
                  <div className="playhead-line" style={{ left: `${playheadPct}%` }} />
                </div>
              </div>
            );
          })}
        </div>
        {chatOffFullscreen && trackCount >= 2 && (
          <p className="system-track-warning" role="status">{t('editor.chatOffFullscreenNote')}</p>
        )}
        {primaryIsSystem && primaryContainsChat && trackCount >= 2 && (
          <p className="system-track-warning">{t('editor.systemTrackWarning')}</p>
        )}
        <p className="timeline-help">{t('editor.timelineHelp')}</p>
      </section>
    </div>
  );
}
