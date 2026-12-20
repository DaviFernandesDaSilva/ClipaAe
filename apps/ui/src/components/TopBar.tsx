import { usePlatform } from '../platform';
import { useEffect, useState, useSyncExternalStore } from 'react';
import {
  Camera,
  FolderOpen,
  Gamepad2,
  Monitor,
  Pause,
  Play,
  Plus,
  RefreshCw,
  Settings,
  Square,
  Video,
  Volume2,
} from 'lucide-react';
import type { RecordingTelemetry } from '../recordingTelemetry';
import type { CaptureMode, Config, RecorderStatus } from '../types';
import { prettyGameName } from '../prettyGameName';
import { isLegacyPublishError } from '../api';
import { useT } from '../i18n';

interface TopBarProps {
  recordingTelemetry: RecordingTelemetry;
  status: RecorderStatus | null;
  recorderOffline?: boolean;
  config: Config | null;
  busyAction: string | null;
  onStartRecorder: () => void;
  onStopRecorder: () => void;
  onSaveClipNow: () => void;
  onScreenRecording: (enabled: boolean) => void;
  onPauseRecording: (paused: boolean) => void;
  onChangeMode: (mode: CaptureMode) => void;
  onOpenFolder: () => void;
  onRefreshClips: () => void;
  onOpenSettings: () => void;
  onAddGame: () => void;
  /** Explicitly add a known game the recorder detected running
   * outside the games list (never added silently). */
  onAddKnownGame?: (exe: string) => void;
  knownGameBusy?: boolean;
  /** Copy the Patch A detection diagnostic (not-capturable state). */
  onCopyDiagnostic?: () => void;
  diagnosticBusy?: boolean;
}

function prettyTarget(target: string | null, t: ReturnType<typeof useT>): string {
  if (!target) return t('topbar.capturing');
  const cleaned = target.replace(/\.exe$/i, '').replace(/-Win\d+-Shipping$/i, '');
  return cleaned;
}

function RecordingTimer({ elapsedMs, observedAt, running }: { elapsedMs: number; observedAt: number; running: boolean }) {
  const t = useT();
  const [seconds, setSeconds] = useState(() => Math.floor(elapsedMs / 1000));
  useEffect(() => {
    let timer: number;
    const update = () => {
      const elapsed = elapsedMs + (running ? Math.max(0, performance.now() - observedAt) : 0);
      const wholeSeconds = Math.floor(elapsed / 1000);
      setSeconds(previous => running ? Math.max(previous, wholeSeconds) : wholeSeconds);
      if (running) timer = window.setTimeout(update, 1000 - elapsed % 1000);
    };
    update();
    return () => window.clearTimeout(timer);
  }, [elapsedMs, observedAt, running]);
  const clock = [Math.floor(seconds / 60), seconds % 60].map(value => String(value).padStart(2, '0')).join(':');
  return <span className="mono" aria-label={t('topbar.recordedTime')}>{clock}</span>;
}

function RecordingMonitor({ telemetry, paused, busy, primaryLabel, audioWarnings, onPause }: {
  telemetry: RecordingTelemetry;
  paused: boolean;
  busy: boolean;
  primaryLabel: string;
  audioWarnings?: (string | null)[];
  onPause: (paused: boolean) => void;
}) {
  const t = useT();
  const { elapsedMs, audioPeaks, observedAt } = useSyncExternalStore(telemetry.subscribe, telemetry.getSnapshot);
  return <div className="recording-monitor" aria-label={t('topbar.recordingControls')}>
    <RecordingTimer elapsedMs={elapsedMs} observedAt={observedAt} running={!paused} />
    <button className="btn-secondary" disabled={busy} onClick={() => onPause(!paused)}>
      {paused ? <Play size={13} /> : <Pause size={13} />}
      {paused ? t('topbar.resumeRecording') : t('topbar.pauseRecording')}
    </button>
    {[primaryLabel, t('topbar.chat'), t('topbar.mic')].map((label, index) => {
      const peak = paused ? 0 : audioPeaks[index] ?? 0;
      const level = peak > 0 ? Math.max(0, 1 + Math.log10(peak / 32768) / 3) : 0;
      return <label className="recording-level" key={label} title={audioWarnings?.[index] ?? undefined}>
        {label} <meter min={0} max={1} value={level} />
      </label>;
    })}
  </div>;
}

export function TopBar({
  recordingTelemetry,
  status,
  recorderOffline = false,
  config,
  busyAction,
  onStartRecorder,
  onStopRecorder,
  onSaveClipNow,
  onScreenRecording,
  onPauseRecording,
  onChangeMode,
  onOpenFolder,
  onRefreshClips,
  onOpenSettings,
  onAddGame,
  onAddKnownGame,
  knownGameBusy = false,
  onCopyDiagnostic,
  diagnosticBusy = false,
}: TopBarProps) {
  const platform = usePlatform();
  const t = useT();
  const mode = status?.mode ?? config?.mode ?? 'GameDetection';
  const desktopMode = platform.os === 'windows' ? 'ScreenCapture' : 'ActiveWindow';
  const fps = status?.fps ?? config?.fps ?? 60;
  const height = status?.height ?? config?.height ?? 1080;
  const bufferSecs = status?.buffer_secs ?? config?.buffer_secs ?? 20;
  const hotkey = status?.hotkey ?? config?.hotkey ?? 'Alt+S';
  const screenRecording = platform.recording && platform.os === 'windows';
  const screenState = status?.screen_recording?.state ?? 'Idle';
  const screenActive = screenState !== 'Idle';
  const clipperOn = status !== null && status.clipper_enabled !== false;
  const screenAction = busyAction === 'screen-start' || busyAction === 'screen-stop' || busyAction === 'recording-pause';
  const screenSaving = screenState === 'Saving' || busyAction === 'screen-stop';
  const paused = screenState === 'Paused';
  const showLevels = screenState === 'Recording' || paused;
  const recordingShortcut = config?.recording_hotkey ?? 'Alt+Shift+S';
  const recording = status?.screen_recording;
  const audioWarnings = [...(status?.audio_warnings ?? []), ...(status?.screen_recording?.audio_warnings ?? [])].filter(Boolean);

  let dotClass = 'offline';
  let statusText = recorderOffline && !status
    ? t('topbar.recorderOffline')
    : platform.recording ? t('topbar.clipperOff') : t('topbar.previewOnly');
  let showAddGame = false;
  let addKnownGame: { exe: string; name: string } | null = null;
  let showCopyDiagnostic = false;
  let detectionDetail: string | null = null;
  if (screenActive) {
    dotClass = screenSaving ? 'saving' : 'recording';
    const target = status?.screen_recording?.target;
    const label = paused ? t('topbar.recordingPaused') : t('topbar.recording');
    statusText = screenSaving ? t('topbar.savingRecording') : screenState === 'Starting' ? t('topbar.startingRecording') : target ? t('topbar.recordingTarget', { label, target }) : label;
  } else if (clipperOn && status) {
    if (status.admin_game) {
      // An elevated game the regular recorder cannot reach: name it and
      // do not offer "Add game" — adding it would not fix elevation.
      dotClass = 'no-game';
      statusText = t('topbar.adminGame', { name: status.admin_game.name });
      showAddGame = false;
    } else if (status.state === 'Recording') {
      dotClass = 'recording';
      statusText = status.target
        ? t('topbar.readyToCaptureGame', { target: prettyGameName(status.target) })
        : t('topbar.buffering', { target: prettyTarget(status.target, t) });
    } else if (status.state === 'Saving') {
      dotClass = 'saving';
      statusText = t('topbar.savingClip');
    } else if (mode === 'GameDetection' && status.detection) {
      // A specific game explains the idle recorder: name it and its
      // action instead of collapsing into "no game detected".
      const detection = status.detection;
      const name = detection.exe ? prettyGameName(detection.exe) : (detection.name ?? '');
      dotClass = 'no-game';
      if (detection.kind === 'minimized_waiting') {
        statusText = t('topbar.gameMinimized', { name });
      } else if (detection.kind === 'known_game_not_listed') {
        statusText = t('topbar.knownGameNotListed', { name });
        if (detection.exe) addKnownGame = { exe: detection.exe, name };
      } else {
        statusText = t('topbar.gameNotCapturable', { name });
        detectionDetail = detection.detail;
        showCopyDiagnostic = true;
      }
    } else if (mode === 'GameDetection' && !status.target) {
      // Idle with no game running: saying "ready to capture" here is
      // what made a tester play a whole session with nothing buffered.
      dotClass = 'no-game';
      statusText = t('topbar.noGameDetected');
      showAddGame = true;
    } else {
      dotClass = 'ready';
      statusText = mode === 'GameDetection' ? t('topbar.readyToCapture') : platform.os === 'windows' ? t('topbar.waitingDisplay') : t('topbar.watchingWindow');
    }
  }

  const recordButtonText = screenSaving ? t('topbar.savingRecordingBtn') : busyAction === 'screen-start' ? t('topbar.startingRecordingBtn')
    : screenActive ? t('topbar.stopRecording') : mode === 'GameDetection' ? t('topbar.recordGame') : t('topbar.recordScreen');
  const modeLocked = screenActive || screenAction || busyAction === 'mode' || busyAction === 'settings';
  const modeLockTitle = screenActive || screenAction ? t('app.stopRecordingFirst') : null;

  return (
    <>
    <header className="top-bar">
      <div className="brand" aria-label="ClipaAe">
        <svg className="brand-mark-img" viewBox="0 0 40 40" aria-hidden="true">
          <rect width="40" height="40" rx="9" fill="#141414" />
          <path d="M28.5 12.5A11 11 0 1 0 28.5 27.5" fill="none" stroke="#fff" strokeWidth="5.5" />
          <path d="M17.5 15.8v8.4l7.2-4.2z" fill="var(--primary)" />
          <text x="30.5" y="36.5" fontFamily="Arial, sans-serif" fontSize="6.5" fontWeight="bold" fill="var(--primary)">Ae</text>
        </svg>
        <span className="brand-title">ClipaAe<span className="brand-period">!</span></span>
      </div>

      <div className="top-center">
        {platform.recording && <div className="mode-switch" role="group" aria-label={t('topbar.captureMode')}>
          <button
            className={mode === 'GameDetection' ? 'active' : ''}
            aria-pressed={mode === 'GameDetection'}
            onClick={() => mode !== 'GameDetection' && onChangeMode('GameDetection')}
            disabled={modeLocked}
            title={modeLockTitle ?? (platform.portal_capture ? t('topbar.captureSelectedTitle') : t('topbar.captureGameTitle'))}
          >
            <Gamepad2 size={13} />
            {platform.portal_capture ? t('topbar.selectedWindow') : t('topbar.games')}
          </button>
          {!platform.portal_capture && <button
            className={mode === desktopMode ? 'active' : ''}
            aria-pressed={mode === desktopMode}
            onClick={() => mode !== desktopMode && onChangeMode(desktopMode)}
            disabled={modeLocked}
            title={modeLockTitle ?? (platform.os === 'windows' ? t('topbar.captureDisplayTitle') : t('topbar.captureWindowTitle'))}
          >
            <Monitor size={13} />
            {platform.os === 'windows' ? t('topbar.screen') : t('topbar.window')}
          </button>}
        </div>}

        {screenRecording && <button
          className={`btn-secondary screen-record-toggle${screenActive ? ' screen-record-active' : ''}`}
          onClick={() => onScreenRecording(!screenActive)}
          disabled={screenAction || screenSaving || busyAction === 'mode' || busyAction === 'settings' || busyAction === 'start' || busyAction === 'stop'}
          title={recording?.shortcut_error ?? `${recordButtonText} (${recordingShortcut})`}
        >
          {screenActive ? <Square size={12} fill="currentColor" /> : <Video size={14} />}
          {recordButtonText}
        </button>}

        {platform.recording && (!clipperOn ? (
          <button
            className="btn-primary recorder-toggle"
            onClick={onStartRecorder}
            disabled={busyAction === 'start' || screenAction}
            title={t('topbar.startBufferingTitle', { seconds: bufferSecs })}
          >
            <Play size={13} fill="currentColor" />
            {busyAction === 'start' ? t('topbar.starting') : t('topbar.startClipper')}
          </button>
        ) : (
          <>
            <button
              className="btn-secondary recorder-toggle"
              onClick={onStopRecorder}
              disabled={busyAction === 'stop' || screenAction}
              title={t('topbar.stopBufferingTitle')}
              aria-label={t('topbar.stopClipper')}
            >
              <Square size={12} fill="currentColor" />
              {busyAction === 'stop' ? t('topbar.stopping') : t('topbar.stopClipper')}
            </button>
            {status?.state === 'Recording' && (
              <button
                className="btn-primary"
                onClick={onSaveClipNow}
                disabled={busyAction === 'save'}
                title={t('topbar.saveLastClipTitle', { seconds: bufferSecs, hotkey })}
              >
                <Camera size={14} />
                {t('topbar.saveClip')}
              </button>
            )}
          </>
        ))}

        <div className={`status-pill ${dotClass}`} role="status" title={detectionDetail ?? (isLegacyPublishError(status?.error) ? t('publish.legacyError') : ((screenActive ? (recording?.error ?? recording?.capture_method) : status?.error) ?? statusText))}>
          <span className={`status-dot ${dotClass}`} />
          <span className="status-label">{statusText}</span>
          {status?.elevated && (
            <span className="admin-badge" aria-label={t('topbar.adminBadgeLabel')} title={t('topbar.adminBadgeLabel')}>
              {t('topbar.adminBadge')}
            </span>
          )}
        </div>

        {showAddGame && (
          <button type="button" className="btn-secondary add-game-btn" onClick={onAddGame}>
            <Plus size={13} />
            {t('topbar.addGame')}
          </button>
        )}

        {addKnownGame && onAddKnownGame && (
          <button type="button" className="btn-secondary add-game-btn" disabled={knownGameBusy}
            onClick={() => onAddKnownGame(addKnownGame.exe)}>
            <Plus size={13} />
            {t('topbar.addKnownGame', { name: addKnownGame.name })}
          </button>
        )}

        {showCopyDiagnostic && onCopyDiagnostic && (
          <button type="button" className="btn-secondary add-game-btn" disabled={diagnosticBusy}
            onClick={onCopyDiagnostic}>
            {t('topbar.copyDiagnostic')}
          </button>
        )}
      </div>

      <div className="top-right">
        <button className="btn-icon" onClick={onOpenFolder} title={t('topbar.openClipsFolder')} aria-label={t('topbar.openClipsFolder')}>
          <FolderOpen size={15} />
        </button>

        <button className="btn-icon" onClick={onRefreshClips} title={t('topbar.rescanFolder')} aria-label={t('topbar.rescanFolder')}>
          <RefreshCw size={15} />
        </button>

        {platform.recording && <div className="meta-chip mono" title={t('topbar.metaTitle')}>
          <span>{bufferSecs}s</span>
          <span>·</span>
          <span>{height === 0 ? t('topbar.native') : `${height}p`}</span>
          <span>·</span>
          <span>{fps}fps</span>
        </div>}

        <button className="btn-secondary" onClick={onOpenSettings} aria-label={t('settings.title')}
          title={audioWarnings.length ? t('topbar.audioNeedsAttention', { warnings: audioWarnings.join('\n') }) : t('settings.title')}>
          <Settings size={14} />
          {t('settings.title')}
          {audioWarnings.length > 0 && <Volume2 size={14} aria-hidden="true" />}
        </button>
      </div>
    </header>
    {showLevels && <RecordingMonitor
      telemetry={recordingTelemetry}
      paused={paused}
      busy={screenAction}
      primaryLabel={mode === 'GameDetection' ? t('topbar.game') : t('topbar.system')}
      audioWarnings={recording?.audio_warnings}
      onPause={onPauseRecording}
    />}
    </>
  );
}
