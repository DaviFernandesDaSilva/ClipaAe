import { usePlatform } from '../platform';
import { useEffect, useState, useSyncExternalStore } from 'react';
import {
  Camera,
  FolderOpen,
  Gamepad2,
  Monitor,
  Pause,
  Play,
  RefreshCw,
  Settings,
  Square,
  Video,
  Volume2,
} from 'lucide-react';
import clipaaeIcon from '../assets/clipaae-mark.svg';
import type { RecordingTelemetry } from '../recordingTelemetry';
import type { CaptureMode, Config, RecorderStatus } from '../types';

interface TopBarProps {
  recordingTelemetry: RecordingTelemetry;
  status: RecorderStatus | null;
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
}

function prettyTarget(target: string | null): string {
  if (!target) return 'Capturing';
  const cleaned = target.replace(/\.exe$/i, '').replace(/-Win\d+-Shipping$/i, '');
  return cleaned;
}

function RecordingTimer({ elapsedMs, observedAt, running }: { elapsedMs: number; observedAt: number; running: boolean }) {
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
  return <span className="mono" aria-label="Recorded time">{clock}</span>;
}

function RecordingMonitor({ telemetry, paused, busy, primaryLabel, audioWarnings, onPause }: {
  telemetry: RecordingTelemetry;
  paused: boolean;
  busy: boolean;
  primaryLabel: string;
  audioWarnings?: (string | null)[];
  onPause: (paused: boolean) => void;
}) {
  const { elapsedMs, audioPeaks, observedAt } = useSyncExternalStore(telemetry.subscribe, telemetry.getSnapshot);
  return <div className="recording-monitor" aria-label="Recording controls">
    <RecordingTimer elapsedMs={elapsedMs} observedAt={observedAt} running={!paused} />
    <button className="btn-secondary" disabled={busy} onClick={() => onPause(!paused)}>
      {paused ? <Play size={13} /> : <Pause size={13} />}
      {paused ? 'Resume Recording' : 'Pause Recording'}
    </button>
    {[primaryLabel, 'Chat', 'Mic'].map((label, index) => {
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
}: TopBarProps) {
  const platform = usePlatform();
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
  const recordingShortcut = config?.recording_hotkey ?? 'Ctrl+Alt+R';
  const recording = status?.screen_recording;
  const audioWarnings = [...(status?.audio_warnings ?? []), ...(status?.screen_recording?.audio_warnings ?? [])].filter(Boolean);

  let dotClass = 'offline';
  let statusText = platform.recording ? 'Clipper off' : 'Library & editor preview';
  if (screenActive) {
    dotClass = screenSaving ? 'saving' : 'recording';
    const target = status?.screen_recording?.target;
    const label = paused ? 'Recording paused' : 'Recording';
    statusText = screenSaving ? 'Saving recording...' : screenState === 'Starting' ? 'Starting recording...' : target ? `${label} · ${target}` : label;
  } else if (clipperOn && status) {
    if (status.state === 'Recording') {
      dotClass = 'recording';
      statusText = `Buffering · ${prettyTarget(status.target)}`;
    } else if (status.state === 'Saving') {
      dotClass = 'saving';
      statusText = 'Saving clip...';
    } else {
      dotClass = 'ready';
      statusText = mode === 'GameDetection' ? 'Ready to capture' : platform.os === 'windows' ? 'Waiting for primary display' : 'Watching active window';
    }
  }

  const recordButtonText = screenSaving ? 'Saving Recording...' : busyAction === 'screen-start' ? 'Starting Recording...'
    : screenActive ? 'Stop Recording' : mode === 'GameDetection' ? 'Record Game' : 'Record Screen';
  const modeLocked = screenActive || screenAction || busyAction === 'mode' || busyAction === 'settings';

  return (
    <>
    <header className="top-bar">
      <div className="brand" aria-label="ClipaAe">
        <img className="brand-mark-img" src={clipaaeIcon} alt="" />
        <span className="brand-title">clipaae<span className="brand-period">.</span></span>
      </div>

      <div className="top-center">
        {platform.recording && <div className="mode-switch" role="group" aria-label="Capture Mode">
          <button
            className={mode === 'GameDetection' ? 'active' : ''}
            aria-pressed={mode === 'GameDetection'}
            onClick={() => mode !== 'GameDetection' && onChangeMode('GameDetection')}
            disabled={modeLocked}
            title={platform.portal_capture ? 'Capture the window selected in the system sharing dialog' : 'Capture the detected game window'}
          >
            <Gamepad2 size={13} />
            {platform.portal_capture ? 'Selected window' : 'Games'}
          </button>
          {!platform.portal_capture && <button
            className={mode === desktopMode ? 'active' : ''}
            aria-pressed={mode === desktopMode}
            onClick={() => mode !== desktopMode && onChangeMode(desktopMode)}
            disabled={modeLocked}
            title={platform.os === 'windows' ? 'Capture the entire primary display' : 'Capture whichever window is currently focused'}
          >
            <Monitor size={13} />
            {platform.os === 'windows' ? 'Screen' : 'Window'}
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
            title={`Start buffering the last ${bufferSecs}s for instant clips`}
          >
            <Play size={13} fill="currentColor" />
            {busyAction === 'start' ? 'Starting...' : 'Start Clipper'}
          </button>
        ) : (
          <>
            <button
              className="btn-secondary recorder-toggle"
              onClick={onStopRecorder}
              disabled={busyAction === 'stop' || screenAction}
              title="Stop buffering replay clips"
              aria-label="Stop Clipper"
            >
              <Square size={12} fill="currentColor" />
              {busyAction === 'stop' ? 'Stopping...' : 'Stop Clipper'}
            </button>
            {status?.state === 'Recording' && (
              <button
                className="btn-primary"
                onClick={onSaveClipNow}
                disabled={busyAction === 'save'}
                title={`Save last ${bufferSecs}s clip (${hotkey})`}
              >
                <Camera size={14} />
                Save Clip
              </button>
            )}
          </>
        ))}

        <div className={`status-pill ${dotClass}`} role="status" title={(screenActive ? (recording?.error ?? recording?.capture_method) : status?.error) ?? statusText}>
          <span className={`status-dot ${dotClass}`} />
          <span className="status-label">{statusText}</span>
        </div>
      </div>

      <div className="top-right">
        <button className="btn-icon" onClick={onOpenFolder} title="Open clips folder" aria-label="Open clips folder">
          <FolderOpen size={15} />
        </button>

        <button className="btn-icon" onClick={onRefreshClips} title="Rescan clips folder" aria-label="Rescan clips folder">
          <RefreshCw size={15} />
        </button>

        {platform.recording && <div className="meta-chip mono" title="Clip Buffer · Resolution · Framerate">
          <span>{bufferSecs}s</span>
          <span>·</span>
          <span>{height === 0 ? 'Native' : `${height}p`}</span>
          <span>·</span>
          <span>{fps}fps</span>
        </div>}

        <button className="btn-secondary" onClick={onOpenSettings} aria-label="Settings"
          title={audioWarnings.length ? `Audio needs attention: ${audioWarnings.join('\n')}` : 'Settings'}>
          <Settings size={14} />
          Settings
          {audioWarnings.length > 0 && <Volume2 size={14} aria-hidden="true" />}
        </button>
      </div>
    </header>
    {showLevels && <RecordingMonitor
      telemetry={recordingTelemetry}
      paused={paused}
      busy={screenAction}
      primaryLabel={mode === 'GameDetection' ? 'Game' : 'System'}
      audioWarnings={recording?.audio_warnings}
      onPause={onPauseRecording}
    />}
    </>
  );
}
