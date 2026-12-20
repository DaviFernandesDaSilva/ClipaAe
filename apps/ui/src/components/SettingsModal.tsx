import { usePlatform } from '../platform';
import { useCallback, useEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react';
import {
  Bell,
  ChevronDown,
  ChevronRight,
  ExternalLink,
  FolderOpen,
  Gamepad2,
  Gauge,
  Keyboard,
  LifeBuoy,
  MessagesSquare,
  Mic,
  Monitor,
  Moon,
  Palette,
  Rocket,
  Scissors,
  Sun,
  Video,
  X,
} from 'lucide-react';
import { exportDiagnostics, getDetectionDiagnostic, getRecorderStatus, listAudioApplications, listAudioDevices, listCaptureApplications, openExternalUrl, pickClipsFolder, previewClipSound, previewOverlay, revealConfigDir, revealInExplorer, selectCaptureSource } from '../api';
import { assumedWidth, estimateClipBytes, formatMB, formatMbps, formatSecs, targetBitrateBps } from '../perf';
import { version as APP_VERSION } from '../../package.json';
import { prettyGameName } from '../prettyGameName';
import { iconForGameLabel } from '../gameIcons';

const FEEDBACK_WHATSAPP = '5588992597379';
import type {
  ApplicationAudioOptions,
  AudioDeviceInfo,
  AudioMode,
  CaptureApplication,
  CaptureMode,
  ClipSound,
  Config,
  OverlayPosition,
  PerfStats,
  RecordingProfile,
  RecordingQuality,
} from '../types';
import { Modal } from './Modal';
import type { ThemePreference } from '../theme';
import type { Updater } from '../updater';
import { UpdateSettings } from './Updates';
import { GamePicker } from './GamePicker';
import { ChatAppPicker } from './ChatAppPicker';
import { chatDisplayName, isExecutableRunning, mergeChatCandidates } from '../chatApps';
import { PermissionSettings } from './Permissions';
import { SettingChoices } from './SettingChoices';
import { useLanguage, useT } from '../i18n';
import { ACCENT_PRESETS, applyAccentColor, normalizeAccent } from '../accent';
import type { Language } from '../types';

interface SettingsModalProps {
  /** Settings tab to open on (e.g. 'library' from the publish banner). */
  initialTab?: string;
  updater: Updater;
  themePreference: ThemePreference;
  onThemeChange: (preference: ThemePreference) => void;
  config: Config;
  audioWarnings?: (string | null)[];
  onClose: () => void;
  onSave: (cfg: Config) => Promise<void>;
}

interface AudioProfileValues {
  audio_mode: AudioMode;
  game_audio_enabled: boolean;
  game_application: string | null;
  chat_application: string | null;
  chat_off_fullscreen: boolean;
  audio_device: string | null;
  chat_device: string | null;
  mic_device: string | null;
  mic_gain_percent: number;
}

/** Microphone capture gain in percent; absent means 100, clamped to 0..200. */
export function clampMicGainPercent(value: number | null | undefined): number {
  if (value == null || !Number.isFinite(value)) return 100;
  return Math.max(0, Math.min(200, Math.round(value)));
}

function micGainDbLabel(percent: number): string {
  if (percent <= 0) return '-∞ dB';
  const db = 20 * Math.log10(percent / 100);
  return `${db > 0 ? '+' : ''}${db.toFixed(1)} dB`;
}

export const PRESET_BUFFER_SECS = [15, 20, 30, 45, 60, 90, 120];
export const FPS_OPTIONS = [30, 45, 60, 120];

export const DEFAULT_FILENAME_PATTERN = 'ClipaAe_{jogo}_{hora}_{minuto}_{dia}_{mes}_{ano}';

const FILENAME_TOKENS = [
  { key: 'jogo', label: 'settings.filename.game' },
  { key: 'minuto', label: 'settings.filename.minute' },
  { key: 'hora', label: 'settings.filename.hour' },
  { key: 'dia', label: 'settings.filename.day' },
  { key: 'mes', label: 'settings.filename.month' },
  { key: 'ano', label: 'settings.filename.year' },
  { key: 'segundo', label: 'settings.filename.second' },
] as const;

/** Mirror of the recorder's file name expansion, for the settings preview. */
export function previewClipFilename(pattern: string): string {
  const now = new Date();
  const pad = (n: number) => String(n).padStart(2, '0');
  const values: Record<string, string> = {
    jogo: 'Counter-Strike_2',
    game: 'Counter-Strike_2',
    ano: String(now.getFullYear()),
    year: String(now.getFullYear()),
    mes: pad(now.getMonth() + 1),
    month: pad(now.getMonth() + 1),
    dia: pad(now.getDate()),
    day: pad(now.getDate()),
    hora: pad(now.getHours()),
    hour: pad(now.getHours()),
    minuto: pad(now.getMinutes()),
    minute: pad(now.getMinutes()),
    segundo: pad(now.getSeconds()),
    second: pad(now.getSeconds()),
    app: 'ClipaAe',
  };
  const expanded = (pattern.trim() || DEFAULT_FILENAME_PATTERN).replace(
    /\{([^}]*)\}/g,
    (whole, token: string) => values[token.trim().toLowerCase()] ?? whole,
  );
  const cleaned = expanded.replace(/[\\/:*?"<>|]/g, '-').trim().replace(/[. ]+$/, '');
  return `${cleaned || 'ClipaAe_clip'}.mp4`;
}
export const HEIGHT_OPTIONS: { label: string; value: number }[] = [
  { label: 'Native', value: 0 },
  { label: '1440p', value: 1440 },
  { label: '1080p', value: 1080 },
  { label: '720p', value: 720 },
];

const SUPPORTED_KEY_CODES = new Set([
  'Backquote',
  'Minus',
  'Equal',
  'BracketLeft',
  'BracketRight',
  'Backslash',
  'Semicolon',
  'Quote',
  'Comma',
  'Period',
  'Slash',
  'IntlBackslash',
  'Space',
  'Tab',
  'Enter',
  'Backspace',
  'Delete',
  'Insert',
  'Home',
  'End',
  'PageUp',
  'PageDown',
  'PrintScreen',
  'Pause',
  'ScrollLock',
  'ArrowUp',
  'ArrowDown',
  'ArrowLeft',
  'ArrowRight',
  'Numpad0',
  'Numpad1',
  'Numpad2',
  'Numpad3',
  'Numpad4',
  'Numpad5',
  'Numpad6',
  'Numpad7',
  'Numpad8',
  'Numpad9',
  'NumpadAdd',
  'NumpadSubtract',
  'NumpadMultiply',
  'NumpadDivide',
  'NumpadDecimal',
  'NumpadEnter',
  'NumpadEqual',
  'NumpadComma',
  'AudioVolumeDown',
  'AudioVolumeUp',
  'AudioVolumeMute',
  'MediaPlayPause',
  'MediaStop',
  'MediaTrackNext',
  'MediaTrackPrevious',
]);

function mapCodeToHotkeyToken(e: KeyboardEvent): string | null {
  const code = e.code;
  if (code) {
    const letter = /^Key([A-Z])$/.exec(code);
    if (letter) return letter[1];
    const digit = /^Digit(\d)$/.exec(code);
    if (digit) return digit[1];
    if (/^F([1-9]|1\d|2[0-4])$/.test(code)) return code;
    if (SUPPORTED_KEY_CODES.has(code)) return code;
    return null;
  }
  const key = e.key;
  if (key === ' ') return 'Space';
  if (/^[a-zA-Z0-9]$/.test(key)) return key.toUpperCase();
  if (/^F([1-9]|1\d|2[0-4])$/i.test(key)) return key.toUpperCase();
  return null;
}

export function formatKeyCombo(e: KeyboardEvent): string | null {
  const ignoreKeys = [
    'Control',
    'Alt',
    'Shift',
    'Meta',
    'OS',
    'CapsLock',
    'NumLock',
    'ScrollLock',
  ];
  const ignoreCodes = [
    'ControlLeft',
    'ControlRight',
    'AltLeft',
    'AltRight',
    'ShiftLeft',
    'ShiftRight',
    'MetaLeft',
    'MetaRight',
    'CapsLock',
    'NumLock',
    'ScrollLock',
    'OSLeft',
    'OSRight',
  ];
  if (ignoreKeys.includes(e.key) || ignoreCodes.includes(e.code)) return null;

  const key = mapCodeToHotkeyToken(e);
  if (!key) return null;

  const parts: string[] = [];
  if (e.ctrlKey) parts.push('Ctrl');
  if (e.altKey) parts.push('Alt');
  if (e.shiftKey) parts.push('Shift');
  if (e.metaKey) parts.push('Super');
  parts.push(key);
  return parts.join('+');
}

function normalizeInitialDraft(config: Config): Config {
  return {
    ...config,
    audio_mode: config.audio_mode ?? 'Devices',
    game_audio_enabled: config.game_audio_enabled ?? true,
    chat_application: config.chat_application ?? null,
    chat_off_fullscreen: config.chat_off_fullscreen ?? true,
    mic_gain_percent: clampMicGainPercent(config.mic_gain_percent),
    open_as_administrator: config.open_as_administrator ?? false,
    // Older configs predate the field; statistics default to on and the
    // first save writes the explicit value.
    telemetry_enabled: config.telemetry_enabled ?? true,
    games: [...config.games],
    recording: config.recording ? { ...config.recording } : undefined,
  };
}

function extractClipAudio(cfg: Config): AudioProfileValues {
  return {
    audio_mode: cfg.audio_mode,
    game_audio_enabled: cfg.game_audio_enabled,
    game_application: cfg.game_application ?? null,
    chat_application: cfg.chat_application ?? null,
    chat_off_fullscreen: cfg.chat_off_fullscreen ?? true,
    audio_device: cfg.audio_device ?? null,
    chat_device: cfg.chat_device ?? null,
    mic_device: cfg.mic_device ?? null,
    mic_gain_percent: clampMicGainPercent(cfg.mic_gain_percent),
  };
}

function extractRecordingAudio(cfg: Config): AudioProfileValues {
  const r = cfg.recording;
  return {
    audio_mode: r?.audio_mode ?? cfg.audio_mode,
    game_audio_enabled: r?.game_audio_enabled ?? cfg.game_audio_enabled,
    game_application: r?.game_application !== undefined && r.game_application !== null
      ? r.game_application
      : (cfg.game_application ?? null),
    chat_application: r?.chat_application !== undefined && r.chat_application !== null
      ? r.chat_application
      : (cfg.chat_application ?? null),
    chat_off_fullscreen: r?.chat_off_fullscreen ?? cfg.chat_off_fullscreen ?? true,
    audio_device: r?.audio_device !== undefined && r.audio_device !== null
      ? r.audio_device
      : (cfg.audio_device ?? null),
    chat_device: r?.chat_device !== undefined && r.chat_device !== null
      ? r.chat_device
      : (cfg.chat_device ?? null),
    mic_device: r?.mic_device !== undefined && r.mic_device !== null
      ? r.mic_device
      : (cfg.mic_device ?? null),
    mic_gain_percent: clampMicGainPercent(r?.mic_gain_percent ?? cfg.mic_gain_percent),
  };
}

function clearRecordingKeys(
  recording: RecordingProfile | undefined,
  keys: (keyof RecordingProfile)[],
): RecordingProfile | undefined {
  if (!recording) return undefined;
  const next: RecordingProfile = { ...recording };
  for (const key of keys) {
    delete next[key];
  }
  const hasAny = Object.values(next).some((value) => value !== undefined && value !== null);
  return hasAny ? next : undefined;
}

function validateAudioProfile(
  values: AudioProfileValues,
  outputs: AudioDeviceInfo[],
  os: string,
  recordingSupported: boolean,
  applicationsSupported: boolean | undefined,
) {
  const outputName = (value: string | null) => {
    if (value === 'sonar') return undefined;
    if (!value || value.toLowerCase() === 'default') return outputs.find((d) => d.is_default)?.name;
    return outputs.find((d) => d.name.toLowerCase().includes(value.toLowerCase()))?.name;
  };
  const sameOutput = values.audio_mode === 'Devices' && !!values.chat_device && values.chat_device !== 'off'
    && values.audio_device !== 'off' && !!outputName(values.audio_device)
    && outputName(values.audio_device) === outputName(values.chat_device);
  const chatInvalid = values.audio_mode === 'Applications' && !!values.chat_application
    && (/[\\/\x00-\x1f]/.test(values.chat_application) || (os === 'windows'
      && (!/\.exe$/i.test(values.chat_application) || /[:*?"<>|]/.test(values.chat_application))));
  const audioNeedsReview = recordingSupported
    && (chatInvalid || (values.audio_mode === 'Applications' && !applicationsSupported));
  return { sameOutput, chatInvalid, audioNeedsReview };
}

interface AudioRoutingSectionProps {
  idPrefix: string;
  values: AudioProfileValues;
  mode: CaptureMode;
  os: string;
  portalCapture?: boolean;
  outputs: AudioDeviceInfo[];
  inputs: AudioDeviceInfo[];
  applications: ApplicationAudioOptions | null;
  applicationsError: boolean;
  captureApplications: CaptureApplication[];
  captureLoading: boolean;
  captureError: boolean;
  gameIcons?: Record<string, string>;
  sameOutput: boolean;
  chatInvalid: boolean;
  audioWarnings?: (string | null)[];
  /** Live microphone peak from the running recording, when there is one. */
  micLevel?: { peak: number; live: boolean };
  headerAction?: ReactNode;
  onRefreshApplications: () => void;
  onLoadCaptureApplications: () => void;
  onChange: (patch: Partial<AudioProfileValues>) => void;
  onBlurApplication: (field: 'chat_application' | 'game_application', trimmed: string | null) => void;
}

function AudioTrack({ icon, name, state, on, onToggle, actions, dimmed, children }: {
  icon: ReactNode;
  name: string;
  state: ReactNode;
  on: boolean;
  onToggle: (on: boolean) => void;
  actions?: ReactNode;
  /** Visual only: the track reads as inactive, controls stay usable. */
  dimmed?: boolean;
  children?: ReactNode;
}) {
  return (
    <div className={`audio-track ${on ? '' : 'off'} ${dimmed ? 'dimmed' : ''}`}>
      <div className="audio-track-main">
        <span className="audio-track-icon" aria-hidden="true">{icon}</span>
        <div className="audio-track-info">
          <strong>{name}</strong>
          <span className="audio-track-state">{state}</span>
        </div>
        {actions}
        <button
          type="button"
          className={`switch-btn ${on ? 'on' : ''}`}
          aria-pressed={on}
          aria-label={name}
          onClick={() => onToggle(!on)}
        >
          <span className="switch-thumb" />
        </button>
      </div>
      {children}
    </div>
  );
}

function AudioRoutingSection({
  idPrefix,
  values,
  mode,
  os,
  portalCapture,
  outputs,
  inputs,
  applications,
  applicationsError,
  captureApplications,
  captureLoading,
  captureError,
  gameIcons,
  sameOutput,
  chatInvalid,
  audioWarnings,
  micLevel,
  headerAction,
  onRefreshApplications,
  onLoadCaptureApplications,
  onChange,
  onBlurApplication,
}: AudioRoutingSectionProps) {
  const t = useT();
  const systemAudio = os === 'windows' && mode === 'ScreenCapture';
  const sonarAvailable = os === 'windows' && (values.audio_device === 'sonar'
    || outputs.some((device) => /^steelseries sonar - (gaming|game|media|aux|auxiliary)( \(|$)/i.test(device.name)));
  const [chatPickerOpen, setChatPickerOpen] = useState(false);
  const openChatPicker = () => {
    setChatPickerOpen(true);
    onLoadCaptureApplications();
  };
  const lastChatRef = useRef<string | null>(null);
  const lastMicRef = useRef<string | null>(null);
  const lastGameDeviceRef = useRef<string | null>(null);
  const lastChatDeviceRef = useRef<string | null>(null);

  const applicationsKnown = applications !== null;
  const applicationsSupported = applications?.supported === true;
  // Application tracks are the main view. While support is still being
  // checked, follow the saved mode; once support is known to be
  // missing (or the check failed), fall back to the device layout.
  const showTracks = values.audio_mode === 'Applications'
    && (applicationsSupported || (!applicationsKnown && !applicationsError));

  const chatExe = values.chat_application?.trim() || null;
  const chatRunning = chatExe !== null && (applicationsKnown
    ? isExecutableRunning(applications?.executables, chatExe)
    : captureApplications.some((app) => app.exe.toLowerCase() === chatExe.toLowerCase()));
  const chatIcon = chatExe === null ? null
    : captureApplications.find((app) => app.exe.toLowerCase() === chatExe.toLowerCase())?.icon
      ?? gameIcons?.[chatExe.toLowerCase()]
      ?? null;
  const chatCandidates = mergeChatCandidates(captureApplications, applications?.executables ?? []);

  const micOn = (values.mic_device ?? 'off') !== 'off';
  const micState = !micOn ? t('common.off')
    : !values.mic_device || values.mic_device === 'default' ? t('audio.defaultMic')
      : values.mic_device;
  const micTrack = (
    <AudioTrack
      icon={<Mic size={20} />}
      name={t('audio.mic')}
      state={micState}
      on={micOn}
      onToggle={(on) => {
        if (on) onChange({ mic_device: lastMicRef.current ?? 'default' });
        else {
          lastMicRef.current = values.mic_device;
          onChange({ mic_device: 'off' });
        }
      }}
    >
      <div className="field-group audio-track-body">
        <label htmlFor={`${idPrefix}-mic-audio`}>{t('audio.mic')}</label>
        <select
          id={`${idPrefix}-mic-audio`}
          value={values.mic_device ?? 'off'}
          onChange={(e) => onChange({ mic_device: e.target.value || 'off' })}
        >
          <option value="off">{t('audio.offDisabled')}</option>
          <option value="default">{t('audio.defaultMic')}</option>
          {inputs.map((dev) => (
            <option key={dev.name} value={dev.name}>
              {dev.name}
              {dev.is_default ? t('audio.defaultSuffix') : ''}
            </option>
          ))}
        </select>
        <label htmlFor={`${idPrefix}-mic-gain`}>{t('audio.micGain')}</label>
        <div className="mic-gain-row">
          <input
            id={`${idPrefix}-mic-gain`}
            type="range"
            className="mic-gain-slider"
            min={0}
            max={200}
            step={5}
            value={values.mic_gain_percent}
            disabled={!micOn}
            style={{ '--volume-pct': `${values.mic_gain_percent / 2}%` } as CSSProperties}
            onChange={(e) => onChange({ mic_gain_percent: clampMicGainPercent(Number(e.target.value)) })}
            onDoubleClick={() => onChange({ mic_gain_percent: 100 })}
            title={t('audio.micGainReset')}
            aria-label={t('audio.micGain')}
          />
          <span className="mic-gain-value mono" title={micGainDbLabel(values.mic_gain_percent)}>
            {values.mic_gain_percent}%
          </span>
        </div>
        <div className="mic-level-row">
          <span>{t('audio.micLevel')}</span>
          <meter
            className="mic-level-meter"
            min={0}
            max={1}
            value={micLevel?.live && micLevel.peak > 0
              ? Math.max(0, Math.min(1, 1 + Math.log10(micLevel.peak / 32768) / 3))
              : 0}
            aria-label={t('audio.micLevel')}
          />
        </div>
        {micLevel?.live && micLevel.peak >= 32767 ? (
          <p className="audio-routing-note mic-level-clipping" role="status">{t('audio.micLevelClipping')}</p>
        ) : !micLevel?.live ? (
          <p className="settings-description">{t('audio.micLevelIdle')}</p>
        ) : null}
        <p className="settings-description">{t('audio.micGainNote')}</p>
      </div>
    </AudioTrack>
  );

  const gameDeviceOn = values.audio_device !== 'off';
  const gameDeviceState = !gameDeviceOn ? t('common.off')
    : values.audio_device === 'sonar' ? 'Sonar Gaming + Media + Aux'
      : !values.audio_device || values.audio_device.toLowerCase() === 'default' ? t('audio.defaultPlayback')
        : values.audio_device;
  const chatDeviceOn = (values.chat_device ?? 'off') !== 'off';
  // Same resolved output as the primary track: the recorder keeps
  // the separate chat track off because the chat is already in the
  // first track. Say so as the track state, not as a side warning.
  const chatDeviceState = sameOutput ? t(systemAudio ? 'audio.sameOutputSystem' : 'audio.sameOutputGame')
    : !chatDeviceOn ? t('common.off')
      : values.chat_device === 'default' ? t('audio.defaultPlayback')
        : values.chat_device;

  // Full-screen capture turns the separate chat track off while this
  // option is on. The chat card says so up front (dimmed header plus
  // a badge and a note) instead of looking fully active.
  const chatOffInFullscreen = systemAudio && values.chat_off_fullscreen;
  const chatOffBadge = <span className="audio-state-badge">{t('audio.chatOffFullscreenBadge')}</span>;
  const chatOffNote = (
    <p className="audio-routing-note audio-track-body" role="status">{t('audio.chatOffFullscreenNote')}</p>
  );

  const chatOffToggle = (
    <div className="toggle-row">
      <div>
        <div style={{ fontWeight: 600 }}>{t('audio.chatOffInGame')}</div>
        <div style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>{t('audio.chatOffInGameHelp')}</div>
      </div>
      <button
        type="button"
        className={`switch-btn ${values.chat_off_fullscreen ? 'on' : ''}`}
        onClick={() => onChange({ chat_off_fullscreen: !values.chat_off_fullscreen })}
        aria-pressed={values.chat_off_fullscreen}
        aria-label={t('audio.chatOffInGame')}
      >
        <span className="switch-thumb" />
      </button>
    </div>
  );

  return (
    <section className="settings-section">
      <div className="settings-section-header">
        <h3>{t('audio.title')}</h3>
        {headerAction}
      </div>
      <p className="settings-description">{t('audio.tracksHelp')}</p>
      {!applicationsSupported && <p className="audio-routing-note">
        {applicationsError ? t('audio.checkError')
          : applications ? os === 'windows' ? t('audio.winBuild') : t('audio.unavailable')
            : t('audio.checking')}
      </p>}
      {showTracks ? <>
        <div className="audio-tracks">
          <AudioTrack
            icon={systemAudio ? <Monitor size={20} /> : <Gamepad2 size={20} />}
            name={t(systemAudio ? 'audio.trackSystem' : 'audio.trackGame')}
            state={t(systemAudio ? 'audio.trackSystemFollows' : 'audio.trackGameFollows')}
            on={values.game_audio_enabled}
            onToggle={(on) => onChange({ game_audio_enabled: on })}
          >
            {systemAudio && <p className="audio-routing-note audio-track-body">{t('audio.noteScreen')}</p>}
            {portalCapture && values.game_audio_enabled && <div className="field-group audio-track-body">
              <label htmlFor={`${idPrefix}-game-audio-application`}>{t('audio.gameAppLabel')}</label>
              <input
                id={`${idPrefix}-game-audio-application`}
                list={`${idPrefix}-game-audio-applications`}
                placeholder={t('audio.gameAppPlaceholder')}
                value={values.game_application ?? ''}
                onChange={(event) => onChange({ game_application: event.target.value || null })}
                onBlur={() => onBlurApplication('game_application', values.game_application?.trim() || null)}
              />
              <datalist id={`${idPrefix}-game-audio-applications`}>{applications?.executables.map((exe) => <option key={exe} value={exe} />)}</datalist>
              <p className="audio-routing-note">{t('audio.gameAppHelp')}</p>
            </div>}
          </AudioTrack>
          <AudioTrack
            icon={chatIcon ? <img src={chatIcon} alt="" width={28} height={28} /> : <MessagesSquare size={20} />}
            name={t('audio.trackChat')}
            state={chatExe === null ? t('audio.chatNone') : <>
              <span>{chatDisplayName(chatExe)}</span>
              <span className={`audio-state-dot ${chatRunning ? 'running' : ''}`} aria-hidden="true" />
              <span>{chatRunning ? t('audio.chatOpenNow') : t('audio.chatNotOpen')}</span>
              <span className="mono">{chatExe}</span>
              {chatOffInFullscreen && chatOffBadge}
            </>}
            dimmed={chatExe !== null && chatOffInFullscreen}
            on={chatExe !== null}
            onToggle={(on) => {
              if (on) {
                if (lastChatRef.current) onBlurApplication('chat_application', lastChatRef.current);
                else openChatPicker();
              } else {
                lastChatRef.current = chatExe;
                setChatPickerOpen(false);
                onChange({ chat_application: null });
              }
            }}
            actions={<button type="button" className="btn-secondary" aria-expanded={chatPickerOpen}
              aria-controls={`${idPrefix}-chat-picker`}
              onClick={() => { if (chatPickerOpen) setChatPickerOpen(false); else openChatPicker(); }}>
              {chatExe === null ? t('audio.chatChoose') : t('audio.chatChange')}
            </button>}
          >
            <div className="audio-track-body">
              {chatOffToggle}
            </div>
            {chatExe !== null && chatOffInFullscreen && chatOffNote}
            {systemAudio && chatExe !== null && values.chat_off_fullscreen && (
              <p className="audio-routing-note audio-track-body" role="status">{t('audio.chatCautionUnknown')}</p>
            )}
            {chatPickerOpen && <div id={`${idPrefix}-chat-picker`} className="audio-track-body">
              <ChatAppPicker
                idPrefix={idPrefix}
                selected={values.chat_application}
                candidates={chatCandidates}
                loading={captureLoading}
                loadError={captureError}
                chatInvalid={chatInvalid}
                windows={os === 'windows'}
                datalistExecutables={applications?.executables ?? []}
                onSelect={(exe) => onBlurApplication('chat_application', exe)}
                onManualChange={(value) => onChange({ chat_application: value })}
                onManualBlur={(trimmed) => onBlurApplication('chat_application', trimmed)}
                onRefresh={() => { onRefreshApplications(); onLoadCaptureApplications(); }}
              />
            </div>}
            {chatInvalid && <p className="audio-routing-note audio-track-body" role="alert">{os === 'windows' ? t('audio.chatInvalidWin') : t('audio.chatInvalid')}</p>}
            {chatExe !== null && applicationsKnown && !chatRunning
              && <p className="audio-routing-note audio-track-body">{t('audio.notRunning', { app: chatExe })}</p>}
          </AudioTrack>
          {micTrack}
        </div>
        <button type="button" className="btn-ghost audio-advanced-link" onClick={() => { setChatPickerOpen(false); onChange({ audio_mode: 'Devices' }); }}>
          {t('audio.useDevices')}
        </button>
      </> : <>
        <p className="audio-routing-note">{os === 'macos' ? t('audio.noteMac') : t('audio.noteDevices')}</p>
        <div className="audio-tracks">
          <AudioTrack
            icon={systemAudio ? <Monitor size={20} /> : <Gamepad2 size={20} />}
            name={t(systemAudio ? 'audio.trackSystem' : 'audio.trackGame')}
            state={gameDeviceState}
            on={gameDeviceOn}
            onToggle={(on) => {
              if (on) onChange({ audio_device: lastGameDeviceRef.current });
              else {
                lastGameDeviceRef.current = values.audio_device;
                onChange({ audio_device: 'off' });
              }
            }}
          >
            <div className="field-group audio-track-body">
              <label htmlFor={`${idPrefix}-game-audio`}>{systemAudio ? t('audio.systemAudio') : t('audio.gameAudio')}</label>
              <select
                id={`${idPrefix}-game-audio`}
                value={values.audio_device?.toLowerCase() === 'default' ? '' : (values.audio_device ?? '')}
                onChange={(e) => onChange({ audio_device: e.target.value || null })}
              >
                <option value="">{t('audio.defaultPlayback')}</option>
                {sonarAvailable && <option value="sonar">Sonar Gaming + Media + Aux</option>}
                <option value="off">{t('audio.offDisabled')}</option>
                {outputs.map((dev) => (
                  <option key={dev.name} value={dev.name}>
                    {dev.name}
                    {dev.is_default ? t('audio.defaultSuffix') : ''}
                  </option>
                ))}
              </select>
            </div>
          </AudioTrack>
          <AudioTrack
            icon={<MessagesSquare size={20} />}
            name={t('audio.trackChat')}
            state={chatDeviceOn && chatOffInFullscreen ? <>{chatDeviceState} {chatOffBadge}</> : chatDeviceState}
            dimmed={chatDeviceOn && chatOffInFullscreen}
            on={chatDeviceOn}
            onToggle={(on) => {
              if (on) onChange({ chat_device: lastChatDeviceRef.current ?? 'default' });
              else {
                lastChatDeviceRef.current = values.chat_device;
                onChange({ chat_device: 'off' });
              }
            }}
          >
            <div className="field-group audio-track-body">
              <label htmlFor={`${idPrefix}-chat-audio`}>{t('audio.chatAudio')}</label>
              <select
                id={`${idPrefix}-chat-audio`}
                value={values.chat_device ?? 'off'}
                onChange={(e) => onChange({ chat_device: e.target.value || 'off' })}
              >
                <option value="off">{t('audio.offDisabled')}</option>
                <option value="default">{t('audio.defaultPlayback')}</option>
                {outputs.map((dev) => (
                  <option key={dev.name} value={dev.name}>
                    {dev.name}
                    {dev.is_default ? t('audio.defaultSuffix') : ''}
                  </option>
                ))}
              </select>
            </div>
            {sameOutput && <p className="audio-routing-note audio-track-body" role="status">{t('audio.sameOutput')}</p>}
            <div className="audio-track-body">
              {chatOffToggle}
            </div>
            {chatDeviceOn && chatOffInFullscreen && chatOffNote}
          </AudioTrack>
          {micTrack}
        </div>
        {applicationsSupported && <button type="button" className="btn-ghost audio-advanced-link" onClick={() => { setChatPickerOpen(false); onChange({ audio_mode: 'Applications' }); }}>
          {t('audio.useApplications')}
        </button>}
      </>}
      {audioWarnings?.filter((m): m is string => Boolean(m)).map((message, i) => <p key={i} className="audio-routing-note" role="status">{t('audio.currentRecorder', { message })}</p>)}
    </section>
  );
}

export function SettingsModal({
  initialTab,
  updater,
  themePreference,
  onThemeChange,
  config,
  audioWarnings,
  onClose,
  onSave,
}: SettingsModalProps) {
  const t = useT();
  const { setLanguage } = useLanguage();
  const platform = usePlatform();
  const [draft, setDraft] = useState<Config>(() => normalizeInitialDraft(config));
  const draftRef = useRef<Config>(draft);
  const initialJson = JSON.stringify(draft);
  const lastSavedJsonRef = useRef<string>(initialJson);
  const lastDispatchedJsonRef = useRef<string>(initialJson);
  const debounceRef = useRef<number | null>(null);
  const fadeTimerRef = useRef<number | null>(null);
  const saveSeqRef = useRef(0);

  const [saveStatus, setSaveStatus] = useState<'idle' | 'saving' | 'saved' | 'error'>('idle');
  const [closeDiscardWarning, setCloseDiscardWarning] = useState(false);
  const [savedFading, setSavedFading] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [diagnosticsState, setDiagnosticsState] = useState<'idle' | 'exporting'>('idle');
  const [diagnosticsPath, setDiagnosticsPath] = useState<string | null>(null);
  const [diagnosticsError, setDiagnosticsError] = useState<string | null>(null);
  const [detectionState, setDetectionState] = useState<'idle' | 'collecting'>('idle');
  const [detectionCopied, setDetectionCopied] = useState(false);
  const [detectionError, setDetectionError] = useState<string | null>(null);
  const [detectionText, setDetectionText] = useState<string | null>(null);
  const [feedbackError, setFeedbackError] = useState<string | null>(null);
  const [statsLinkError, setStatsLinkError] = useState<string | null>(null);
  const openStatsPrivacy = async () => {
    setStatsLinkError(null);
    try {
      await openExternalUrl('https://clipaae.vercel.app/stats.html#privacidade');
    } catch {
      setStatsLinkError(t('settings.stats.linkError'));
    }
  };
  const openWhatsAppFeedback = async (kind: 'suggestion' | 'bug') => {
    setFeedbackError(null);
    const text = t(kind === 'suggestion' ? 'settings.feedback.suggestionText' : 'settings.feedback.bugText', { version: APP_VERSION });
    try {
      await openExternalUrl(`https://wa.me/${FEEDBACK_WHATSAPP}?text=${encodeURIComponent(text)}`);
    } catch {
      setFeedbackError(t('settings.feedback.error'));
    }
  };

  const onExportDiagnostics = async () => {
    setDiagnosticsState('exporting');
    setDiagnosticsError(null);
    try {
      const path = await exportDiagnostics();
      if (path) setDiagnosticsPath(path);
    } catch (e) {
      setDiagnosticsError(t('settings.diagnostics.failed', { error: String(e) }));
    } finally {
      setDiagnosticsState('idle');
    }
  };

  const onCopyDetectionDiagnostic = async () => {
    setDetectionState('collecting');
    setDetectionCopied(false);
    setDetectionError(null);
    setDetectionText(null);
    try {
      const text = await getDetectionDiagnostic();
      try {
        await navigator.clipboard.writeText(text);
        setDetectionCopied(true);
      } catch {
        // No clipboard access: show the text for manual copying
        // instead of failing silently.
        setDetectionText(text);
      }
    } catch (e) {
      setDetectionError(t('settings.diagnostics.detectionCopyFailed', { error: String(e) }));
    } finally {
      setDetectionState('idle');
    }
  };

  const [activeTab, setActiveTab] = useState(initialTab ?? 'clipping');
  const bodyRef = useRef<HTMLDivElement>(null);
  const categories = [
    ...(platform.recording
      ? [
          { id: 'clipping', label: t('settings.cat.clipping'), icon: Scissors },
          { id: 'recording', label: t('settings.cat.recording'), icon: Video },
          { id: 'capture', label: t('settings.cat.capture'), icon: Gamepad2 },
          { id: 'performance', label: t('settings.cat.performance'), icon: Gauge },
        ]
      : []),
    { id: 'library', label: t('settings.cat.library'), icon: FolderOpen },
    { id: 'appearance', label: t('settings.cat.appearance'), icon: Palette },
    ...(platform.clip_notifications
      ? [{ id: 'notifications', label: t('settings.cat.notifications'), icon: Bell }]
      : []),
    ...(platform.recording
      ? [{ id: 'startup', label: t('settings.cat.startup'), icon: Rocket }]
      : []),
    { id: 'support', label: t('settings.cat.support'), icon: LifeBuoy },
  ];
  const currentTab = categories.some((cat) => cat.id === activeTab) ? activeTab : categories[0].id;
  const panelHeads = {
    clipping: { label: 'settings.cat.clipping', desc: 'settings.cat.clipping.desc' },
    recording: { label: 'settings.cat.recording', desc: 'settings.cat.recording.desc' },
    capture: { label: 'settings.cat.capture', desc: 'settings.cat.capture.desc' },
    performance: { label: 'settings.cat.performance', desc: 'settings.cat.performance.desc' },
    library: { label: 'settings.cat.library', desc: 'settings.cat.library.desc' },
    appearance: { label: 'settings.cat.appearance', desc: 'settings.cat.appearance.desc' },
    notifications: { label: 'settings.cat.notifications', desc: 'settings.cat.notifications.desc' },
    startup: { label: 'settings.cat.startup', desc: 'settings.cat.startup.desc' },
    support: { label: 'settings.cat.support', desc: 'settings.cat.support.desc' },
  } as const;
  const panelHead = (id: keyof typeof panelHeads) => (
    <div className="settings-panel-head">
      <h3>{t(panelHeads[id].label)}</h3>
      <p>{t(panelHeads[id].desc)}</p>
    </div>
  );

  const [devices, setDevices] = useState<AudioDeviceInfo[]>([]);
  const [applications, setApplications] = useState<ApplicationAudioOptions | null>(null);
  const [applicationsError, setApplicationsError] = useState(false);
  const [captureApplications, setCaptureApplications] = useState<CaptureApplication[]>([]);
  const [captureLoading, setCaptureLoading] = useState(false);
  const [captureAppsError, setCaptureAppsError] = useState(false);
  const [recordingKey, setRecordingKey] = useState<'hotkey' | 'recording_hotkey' | null>(null);
  const [hotkeyError, setHotkeyError] = useState<string | null>(null);
  const [captureError, setCaptureError] = useState<string | null>(null);
  // Games list collapse: null = automatic (long lists start folded so
  // the section does not flood the modal; short lists stay open).
  const [gamesExpanded, setGamesExpanded] = useState<boolean | null>(null);
  const [gamesQuery, setGamesQuery] = useState('');
  const [perf, setPerf] = useState<PerfStats | null>(null);

  // Live microphone level for the gain meter. The recorder only
  // measures peaks while a long recording runs and its status is
  // polled, so this reuses that path instead of opening the mic here.
  const [micLevel, setMicLevel] = useState<{ peak: number; live: boolean }>({ peak: 0, live: false });
  useEffect(() => {
    if ((currentTab !== 'clipping' && currentTab !== 'recording') || !platform.recording) return;
    let alive = true;
    const read = () => {
      getRecorderStatus()
        .then((st) => {
          if (!alive) return;
          const recording = st?.screen_recording;
          const next = {
            peak: recording?.audio_peaks?.[2] ?? 0,
            live: recording?.state === 'Recording',
          };
          // Skip the re-render when nothing changed (the common idle case).
          setMicLevel((prev) => (prev.peak === next.peak && prev.live === next.live ? prev : next));
        })
        .catch(() => { if (alive) setMicLevel((prev) => (prev.live ? { peak: 0, live: false } : prev)); });
    };
    read();
    const timer = window.setInterval(read, 250);
    return () => { alive = false; window.clearInterval(timer); };
  }, [currentTab, platform.recording]);

  // Live performance numbers while the Desempenho tab is open.
  useEffect(() => {
    if (currentTab !== 'performance' || !platform.recording) return;
    let alive = true;
    const read = () => {
      getRecorderStatus()
        .then((st) => { if (alive) setPerf(st?.perf ?? null); })
        .catch(() => { if (alive) setPerf(null); });
    };
    read();
    const timer = window.setInterval(read, 1000);
    return () => { alive = false; window.clearInterval(timer); };
  }, [currentTab, platform.recording]);

  const updateDraft = useCallback((updaterFn: (prev: Config) => Config) => {
    setCloseDiscardWarning(false);
    setDraft((prev) => {
      const next = updaterFn(prev);
      draftRef.current = next;
      return next;
    });
  }, []);

  const clearFadeTimer = useCallback(() => {
    if (fadeTimerRef.current !== null) {
      window.clearTimeout(fadeTimerRef.current);
      fadeTimerRef.current = null;
    }
  }, []);

  const clearDebounce = useCallback(() => {
    if (debounceRef.current !== null) {
      window.clearTimeout(debounceRef.current);
      debounceRef.current = null;
    }
  }, []);

  useEffect(() => () => {
    clearDebounce();
    clearFadeTimer();
  }, [clearDebounce, clearFadeTimer]);

  const changeTab = (tab: string) => {
    setRecordingKey(null);
    setHotkeyError(null);
    setActiveTab(tab);
    if (bodyRef.current) bodyRef.current.scrollTop = 0;
  };

  useEffect(() => {
    if (!platform.recording) return;
    listAudioDevices()
      .then(setDevices)
      .catch(() => setDevices([]));
  }, [platform.recording]);

  const refreshApplications = useCallback(() => {
    if (!platform.recording) return;
    setApplicationsError(false);
    listAudioApplications().then(setApplications).catch(() => setApplicationsError(true));
  }, [platform.recording]);

  // Window/icon scans run only on request (same discipline as the game
  // picker): the chat picker asks for the list when it opens.
  const loadCaptureApplications = useCallback(() => {
    if (!platform.recording) return;
    setCaptureLoading(true);
    setCaptureAppsError(false);
    listCaptureApplications()
      .then(setCaptureApplications)
      .catch(() => setCaptureAppsError(true))
      .finally(() => setCaptureLoading(false));
  }, [platform.recording]);
  useEffect(refreshApplications, [refreshApplications]);

  useEffect(() => {
    if (!recordingKey) return;
    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.code === 'Escape' || e.key === 'Escape') {
        setRecordingKey(null);
        setHotkeyError(null);
        return;
      }
      const ignoreCodes = [
        'ControlLeft',
        'ControlRight',
        'AltLeft',
        'AltRight',
        'ShiftLeft',
        'ShiftRight',
        'MetaLeft',
        'MetaRight',
      ];
      if (
        ignoreCodes.includes(e.code) ||
        ['Control', 'Alt', 'Shift', 'Meta', 'OS'].includes(e.key)
      ) {
        return;
      }
      const combo = formatKeyCombo(e);
      if (combo) {
        updateDraft((d) => ({ ...d, [recordingKey]: combo }));
        setHotkeyError(null);
        setRecordingKey(null);
      } else {
        setHotkeyError(t('settings.hotkey.unsupported'));
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [recordingKey, updateDraft]);

  const outputs = devices.filter((d) => d.kind === 'Output');
  const inputs = devices.filter((d) => d.kind === 'Input');
  const clipAudio = extractClipAudio(draft);
  const recordingAudio = extractRecordingAudio(draft);
  const clipValidation = validateAudioProfile(
    clipAudio,
    outputs,
    platform.os,
    platform.recording,
    applications?.supported,
  );
  const recordingValidation = validateAudioProfile(
    recordingAudio,
    outputs,
    platform.os,
    platform.recording,
    applications?.supported,
  );
  const anyAudioNeedsReview = clipValidation.audioNeedsReview || recordingValidation.audioNeedsReview;
  const reviewTab = clipValidation.audioNeedsReview ? 'clipping' : 'recording';

  const runSave = useCallback(async (next: Config, force = false) => {
    const snapshot = JSON.stringify(next);
    if (!force && snapshot === lastDispatchedJsonRef.current) return;
    lastDispatchedJsonRef.current = snapshot;
    const seq = ++saveSeqRef.current;
    clearFadeTimer();
    setSavedFading(false);
    setSaveError(null);
    setSaveStatus('saving');
    try {
      await onSave(next);
      lastSavedJsonRef.current = snapshot;
      if (saveSeqRef.current === seq) {
        setSaveStatus('saved');
        fadeTimerRef.current = window.setTimeout(() => {
          setSavedFading(true);
          fadeTimerRef.current = window.setTimeout(() => {
            setSaveStatus((current) => (current === 'saved' ? 'idle' : current));
            setSavedFading(false);
          }, 300);
        }, 2000);
      }
    } catch (error) {
      lastDispatchedJsonRef.current = lastSavedJsonRef.current;
      if (saveSeqRef.current === seq) {
        setSaveError(error instanceof Error ? error.message : String(error));
        setSaveStatus('error');
      }
    }
  }, [clearFadeTimer, onSave]);

  useEffect(() => {
    draftRef.current = draft;
    clearDebounce();
    const snapshot = JSON.stringify(draft);
    if (snapshot === lastDispatchedJsonRef.current) return;
    clearFadeTimer();
    setSavedFading(false);
    setSaveStatus((current) => (current === 'saved' || current === 'error' ? 'idle' : current));
    if (recordingKey !== null || anyAudioNeedsReview) return;
    debounceRef.current = window.setTimeout(() => {
      debounceRef.current = null;
      void runSave(draftRef.current);
    }, 600);
    return clearDebounce;
  }, [draft, recordingKey, anyAudioNeedsReview, clearDebounce, clearFadeTimer, runSave]);

  const flushImmediate = useCallback((next: Config) => {
    clearDebounce();
    const audioValues = extractClipAudio(next);
    const recAudioValues = extractRecordingAudio(next);
    const invalid =
      validateAudioProfile(audioValues, outputs, platform.os, platform.recording, applications?.supported).audioNeedsReview ||
      validateAudioProfile(recAudioValues, outputs, platform.os, platform.recording, applications?.supported).audioNeedsReview;
    if (recordingKey !== null || invalid) return;
    if (JSON.stringify(next) === lastDispatchedJsonRef.current) return;
    void runSave(next);
  }, [clearDebounce, outputs, platform.os, platform.recording, applications?.supported, recordingKey, runSave]);

  const handleClose = useCallback(async () => {
    const pending = draftRef.current;
    const pendingDiff = JSON.stringify(pending) !== lastSavedJsonRef.current;
    if (pendingDiff && anyAudioNeedsReview) {
      // Autosave is blocked by the audio review; closing would
      // silently drop every unsaved edit, so ask first.
      if (!closeDiscardWarning) {
        setCloseDiscardWarning(true);
        return;
      }
      onClose();
      return;
    }
    if (pendingDiff) {
      clearDebounce();
      await runSave(pending, true);
      // The save failed: the error banner names the cause and the
      // modal stays open instead of swallowing the failure.
      if (JSON.stringify(pending) !== lastSavedJsonRef.current) return;
    } else {
      clearDebounce();
    }
    onClose();
  }, [anyAudioNeedsReview, clearDebounce, closeDiscardWarning, onClose, runSave]);

  const handleBrowseFolder = async () => {
    const picked = await pickClipsFolder(draft.clips_dir);
    if (picked) {
      updateDraft((d) => ({ ...d, clips_dir: picked }));
    }
  };

  const effectiveRecordingHeight = draft.recording?.height ?? draft.height;
  const effectiveRecordingFps = draft.recording?.fps ?? draft.fps;
  const hasRecordingVideoOverrides = draft.recording?.height != null || draft.recording?.fps != null;
  const hasRecordingAudioOverrides = Boolean(
    draft.recording &&
    (draft.recording.audio_mode != null ||
      draft.recording.game_audio_enabled != null ||
      draft.recording.game_application !== undefined ||
      draft.recording.chat_application !== undefined ||
      draft.recording.chat_off_fullscreen != null ||
      draft.recording.audio_device !== undefined ||
      draft.recording.chat_device !== undefined ||
      draft.recording.mic_device !== undefined ||
      draft.recording.mic_gain_percent != null),
  );

  const updateRecordingAudio = (patch: Partial<AudioProfileValues>) => {
    updateDraft((d) => {
      const nextRec: RecordingProfile = { ...(d.recording ?? {}) };
      if ('audio_mode' in patch) nextRec.audio_mode = patch.audio_mode;
      if ('game_audio_enabled' in patch) nextRec.game_audio_enabled = patch.game_audio_enabled;
      if ('chat_off_fullscreen' in patch) nextRec.chat_off_fullscreen = patch.chat_off_fullscreen;
      if ('audio_device' in patch) {
        if (patch.audio_device === null) {
          if (d.audio_device && d.audio_device.toLowerCase() !== 'default') {
            nextRec.audio_device = 'default';
          } else {
            delete nextRec.audio_device;
          }
        } else {
          nextRec.audio_device = patch.audio_device;
        }
      }
      if ('chat_device' in patch) nextRec.chat_device = patch.chat_device;
      if ('mic_device' in patch) nextRec.mic_device = patch.mic_device;
      if ('mic_gain_percent' in patch) nextRec.mic_gain_percent = patch.mic_gain_percent;
      if ('chat_application' in patch) {
        if (patch.chat_application === null) {
          if (d.chat_application) nextRec.chat_application = '';
          else delete nextRec.chat_application;
        } else {
          nextRec.chat_application = patch.chat_application;
        }
      }
      if ('game_application' in patch) {
        if (patch.game_application === null) {
          if (d.game_application) nextRec.game_application = '';
          else delete nextRec.game_application;
        } else {
          nextRec.game_application = patch.game_application;
        }
      }
      const hasAny = Object.values(nextRec).some((v) => v !== undefined && v !== null);
      return { ...d, recording: hasAny ? nextRec : undefined };
    });
  };

  const clipsFolderSection = (
    <section className="settings-section">
      <h3>
        <label htmlFor="clips-folder">{t('settings.clipsFolder')}</label>
      </h3>
      <div className="field-row">
        <input
          type="text"
          id="clips-folder"
          className="mono"
          value={draft.clips_dir}
          onChange={(e) => updateDraft((d) => ({ ...d, clips_dir: e.target.value }))}
          onBlur={() => flushImmediate(draftRef.current)}
        />
        <button type="button" className="btn-secondary" onClick={handleBrowseFolder}>
          <FolderOpen size={14} />
          {t('settings.browse')}
        </button>
      </div>
    </section>
  );

  return (
    <Modal titleId="settings-title" busy={false} onClose={() => void handleClose()} wide>
      <div className="modal-header">
        <div className="modal-title-group">
          <div>
            <h2 id="settings-title">{t('settings.title')}</h2>
            <p className="modal-subtitle">
              {t('settings.subtitle')}
            </p>
          </div>
        </div>
        <div className="modal-title-group">
          <button
            className="btn-icon"
            onClick={() => void handleClose()}
            aria-label={t('settings.close')}
          >
            <X size={15} />
          </button>
        </div>
      </div>

      <div className="settings-layout">
      <div className="settings-nav" role="tablist" aria-orientation="vertical" aria-label={t('settings.categories')}>
        {categories.map((cat, index) => {
          const Icon = cat.icon;
          return (
          <button
            key={cat.id}
            type="button"
            role="tab"
            className={`nav-item ${currentTab === cat.id ? 'active' : ''}`}
            id={`settings-tab-${cat.id}`}
            aria-selected={currentTab === cat.id}
            aria-controls={`settings-panel-${cat.id}`}
            tabIndex={currentTab === cat.id ? 0 : -1}
            onClick={() => changeTab(cat.id)}
            onKeyDown={(event) => {
              const offset = event.key === 'ArrowDown' || event.key === 'ArrowRight' ? 1
                : event.key === 'ArrowUp' || event.key === 'ArrowLeft' ? -1 : 0;
              if (!offset && event.key !== 'Home' && event.key !== 'End') return;
              event.preventDefault();
              const next = event.key === 'Home' ? 0 : event.key === 'End' ? categories.length - 1
                : (index + offset + categories.length) % categories.length;
              changeTab(categories[next].id);
              document.getElementById(`settings-tab-${categories[next].id}`)?.focus();
            }}
          >
            <Icon size={16} aria-hidden="true" />
            <span>{cat.label}</span>
          </button>
          );
        })}
      </div>

      <div className="modal-body settings-body" ref={bodyRef}>
        <fieldset className="modal-fields">
          {platform.recording ? (
            <>
              <div
                id="settings-panel-clipping"
                className="settings-panel"
                role="tabpanel"
                aria-labelledby="settings-tab-clipping"
                hidden={currentTab !== 'clipping'}
                tabIndex={0}
              >
                {panelHead('clipping')}
                <section className="settings-section">
                  <h3>{t('settings.replay.title')}</h3>
                  <p className="settings-description">{t('settings.replay.help')}</p>
                  <SettingChoices
                    id="capture-buffer"
                    label={t('settings.replay.length')}
                    value={draft.buffer_secs}
                    describedBy="capture-buffer-help"
                    options={[
                      ...PRESET_BUFFER_SECS.map((value) => ({ value, label: `${value}s` })),
                      ...(!PRESET_BUFFER_SECS.includes(draft.buffer_secs) ? [{ value: draft.buffer_secs, label: t('settings.replay.custom', { value: draft.buffer_secs }) }] : []),
                    ]}
                    onChange={(buffer_secs) => updateDraft((d) => ({ ...d, buffer_secs }))}
                  />
                  <p id="capture-buffer-help" className="capture-mode-help">
                    {t('settings.replay.memoryHelp')}
                  </p>
                  <div className="field-group">
                    <label htmlFor="capture-hotkey">{t('settings.hotkey.save')}</label>
                    <button
                      type="button"
                      id="capture-hotkey"
                      className={`hotkey-recorder mono ${recordingKey === 'hotkey' ? 'listening' : ''}`}
                      onClick={() => {
                        setHotkeyError(null);
                        setRecordingKey('hotkey');
                      }}
                    >
                      <span
                        style={{
                          display: 'inline-flex',
                          alignItems: 'center',
                          gap: 7,
                        }}
                      >
                        <Keyboard size={14} />
                        {recordingKey === 'hotkey'
                          ? t('settings.hotkey.press')
                          : draft.hotkey}
                      </span>
                      <span style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>
                        {recordingKey === 'hotkey' ? t('settings.hotkey.listening') : t('settings.hotkey.change')}
                      </span>
                    </button>
                    {recordingKey === 'hotkey' && hotkeyError && (
                      <div
                        style={{
                          fontSize: 11,
                          color: 'var(--danger-text)',
                          marginTop: 4,
                        }}
                      >
                        {hotkeyError}
                      </div>
                    )}
                  </div>
                </section>


                <section className="settings-section">
                  <h3>{t('settings.video.title')}</h3>
                  <div className="settings-grid">
                    <SettingChoices
                      id="capture-resolution"
                      label={t('settings.video.resolution')}
                      value={draft.height}
                      options={[
                        ...HEIGHT_OPTIONS.map((option) => option.value === 0 ? { ...option, label: t('settings.video.native') } : option),
                        ...(!HEIGHT_OPTIONS.some((option) => option.value === draft.height)
                          ? [{ value: draft.height, label: `${draft.height}p` }]
                          : []),
                      ]}
                      onChange={(height) => updateDraft((d) => ({ ...d, height }))}
                    />
                    <SettingChoices
                      id="capture-fps"
                      label={t('settings.video.fps')}
                      value={draft.fps}
                      options={[
                        ...FPS_OPTIONS.map((value) => ({ value, label: `${value} FPS` })),
                        ...(!FPS_OPTIONS.includes(draft.fps) ? [{ value: draft.fps, label: `${draft.fps} FPS` }] : []),
                      ]}
                      onChange={(fps) => updateDraft((d) => ({ ...d, fps }))}
                    />
                  </div>
                  <SettingChoices<RecordingQuality>
                    id="capture-quality"
                    label={t('settings.video.quality')}
                    value={draft.quality ?? 'balanced'}
                    options={[
                      { value: 'economy', label: t('settings.video.qualityEconomy') },
                      { value: 'balanced', label: t('settings.video.qualityBalanced') },
                      { value: 'high', label: t('settings.video.qualityHigh') },
                    ]}
                    onChange={(quality) => updateDraft((d) => ({ ...d, quality }))}
                  />
                  <p className="settings-description">{t('settings.video.qualityHelp')}</p>
                </section>

                <AudioRoutingSection
                  idPrefix="clip"
                  values={clipAudio}
                  mode={draft.mode}
                  os={platform.os}
                  portalCapture={platform.portal_capture}
                  outputs={outputs}
                  inputs={inputs}
                  applications={applications}
                  applicationsError={applicationsError}
                  captureApplications={captureApplications}
                  captureLoading={captureLoading}
                  captureError={captureAppsError}
                  gameIcons={draft.game_icons}
                  sameOutput={clipValidation.sameOutput}
                  chatInvalid={clipValidation.chatInvalid}
                  audioWarnings={audioWarnings}
                  micLevel={micLevel}
                  onRefreshApplications={refreshApplications}
                  onLoadCaptureApplications={loadCaptureApplications}
                  onChange={(patch) => updateDraft((d) => ({ ...d, ...patch }))}
                  onBlurApplication={(field, trimmed) => {
                    let nextDraft = draftRef.current;
                    updateDraft((d) => {
                      nextDraft = { ...d, [field]: trimmed };
                      return nextDraft;
                    });
                    flushImmediate(nextDraft);
                  }}
                />

                <section className="settings-section">
                  <h3>{t('settings.filename.title')}</h3>
                  <p className="settings-description">{t('settings.filename.help')}</p>
                  <div className="field-group">
                    <input
                      id="clip-filename-pattern"
                      type="text"
                      value={draft.clip_filename_pattern}
                      spellCheck={false}
                      onChange={(e) =>
                        updateDraft((d) => ({ ...d, clip_filename_pattern: e.target.value }))
                      }
                      aria-label={t('settings.filename.title')}
                    />
                  </div>
                  <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                    {FILENAME_TOKENS.map((token) => (
                      <button
                        key={token.key}
                        type="button"
                        className="btn-ghost"
                        style={{ fontSize: 11, padding: '4px 8px' }}
                        onClick={() =>
                          updateDraft((d) => ({
                            ...d,
                            clip_filename_pattern: `${d.clip_filename_pattern}{${token.key}}`,
                          }))
                        }
                      >
                        {`{${token.key}}`} · {t(token.label)}
                      </button>
                    ))}
                  </div>
                  <div style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>
                    {t('settings.filename.preview')}:{' '}
                    <span className="mono">{previewClipFilename(draft.clip_filename_pattern)}</span>
                  </div>
                  <div>
                    <button
                      type="button"
                      className="btn-ghost"
                      onClick={() =>
                        updateDraft((d) => ({
                          ...d,
                          clip_filename_pattern: DEFAULT_FILENAME_PATTERN,
                        }))
                      }
                    >
                      {t('settings.filename.reset')}
                    </button>
                  </div>
                </section>
              </div>

              <div
                id="settings-panel-recording"
                className="settings-panel"
                role="tabpanel"
                aria-labelledby="settings-tab-recording"
                hidden={currentTab !== 'recording'}
                tabIndex={0}
              >
                {panelHead('recording')}
                <section className="settings-section">
                  <div className="field-group">
                    <label htmlFor="stretch-mode">{t('settings.stretchMode')}</label>
                    <select
                      id="stretch-mode"
                      value={draft.stretch_mode}
                      onChange={(e) =>
                        updateDraft((d) => ({ ...d, stretch_mode: e.target.value as Config['stretch_mode'] }))
                      }
                    >
                      <option value="auto">{t('settings.stretchMode.auto')}</option>
                      <option value="always">{t('settings.stretchMode.always')}</option>
                      <option value="never">{t('settings.stretchMode.never')}</option>
                    </select>
                    <div style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>
                      {t('settings.stretchMode.help')}
                    </div>
                  </div>
                </section>
                {platform.os === 'windows' && (
                  <section className="settings-section">
                    <h3>{t('settings.recordingShortcut')}</h3>
                    <button
                      type="button"
                      className={`hotkey-recorder mono ${recordingKey === 'recording_hotkey' ? 'listening' : ''}`}
                      aria-label={t('settings.recordingShortcut.aria')}
                      onClick={() => {
                        setRecordingKey('recording_hotkey');
                        setHotkeyError(null);
                      }}
                    >
                      <span
                        style={{
                          display: 'inline-flex',
                          alignItems: 'center',
                          gap: 7,
                        }}
                      >
                        <Keyboard size={14} />
                        {recordingKey === 'recording_hotkey'
                          ? t('settings.hotkey.pressShort')
                          : (draft.recording_hotkey ?? 'Alt+Shift+S')}
                      </span>
                      <span style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>
                        {recordingKey === 'recording_hotkey' ? t('settings.hotkey.listening') : t('settings.hotkey.change')}
                      </span>
                    </button>
                    {recordingKey === 'recording_hotkey' && hotkeyError && <p role="alert">{hotkeyError}</p>}
                  </section>
                )}

                <section className="settings-section">
                  <div className="settings-section-header">
                    <h3>{t('settings.video.title')}</h3>
                    <button
                      type="button"
                      className="settings-reset-link"
                      disabled={!hasRecordingVideoOverrides}
                      onClick={() => updateDraft((d) => ({
                        ...d,
                        recording: clearRecordingKeys(d.recording, ['height', 'fps']),
                      }))}
                    >
                      {t('settings.sameAsClips')}
                    </button>
                  </div>
                  <div className="settings-grid">
                    <SettingChoices
                      id="recording-resolution"
                      label={t('settings.video.resolution')}
                      value={effectiveRecordingHeight}
                      options={[
                        ...HEIGHT_OPTIONS.map((option) => option.value === 0 ? { ...option, label: t('settings.video.native') } : option),
                        ...(!HEIGHT_OPTIONS.some((option) => option.value === effectiveRecordingHeight)
                          ? [{ value: effectiveRecordingHeight, label: `${effectiveRecordingHeight}p` }]
                          : []),
                      ]}
                      onChange={(height) => updateDraft((d) => ({
                        ...d,
                        recording: { ...(d.recording ?? {}), height },
                      }))}
                    />
                    <SettingChoices
                      id="recording-fps"
                      label={t('settings.video.fps')}
                      value={effectiveRecordingFps}
                      options={[
                        ...FPS_OPTIONS.map((value) => ({ value, label: `${value} FPS` })),
                        ...(!FPS_OPTIONS.includes(effectiveRecordingFps)
                          ? [{ value: effectiveRecordingFps, label: `${effectiveRecordingFps} FPS` }]
                          : []),
                      ]}
                      onChange={(fps) => updateDraft((d) => ({
                        ...d,
                        recording: { ...(d.recording ?? {}), fps },
                      }))}
                    />
                  </div>
                </section>

                <AudioRoutingSection
                  idPrefix="recording"
                  values={recordingAudio}
                  mode={draft.mode}
                  os={platform.os}
                  portalCapture={platform.portal_capture}
                  outputs={outputs}
                  inputs={inputs}
                  applications={applications}
                  applicationsError={applicationsError}
                  captureApplications={captureApplications}
                  captureLoading={captureLoading}
                  captureError={captureAppsError}
                  gameIcons={draft.game_icons}
                  sameOutput={recordingValidation.sameOutput}
                  chatInvalid={recordingValidation.chatInvalid}
                  audioWarnings={audioWarnings}
                  micLevel={micLevel}
                  headerAction={
                    <button
                      type="button"
                      className="settings-reset-link"
                      disabled={!hasRecordingAudioOverrides}
                      onClick={() => updateDraft((d) => ({
                        ...d,
                        recording: clearRecordingKeys(d.recording, [
                          'audio_mode',
                          'game_audio_enabled',
                          'game_application',
                          'chat_application',
                          'chat_off_fullscreen',
                          'audio_device',
                          'chat_device',
                          'mic_device',
                          'mic_gain_percent',
                        ]),
                      }))}
                    >
                      {t('settings.sameAsClips')}
                    </button>
                  }
                  onRefreshApplications={refreshApplications}
                  onLoadCaptureApplications={loadCaptureApplications}
                  onChange={updateRecordingAudio}
                  onBlurApplication={(field, trimmed) => {
                    let nextDraft = draftRef.current;
                    updateDraft((d) => {
                      const nextRec: RecordingProfile = { ...(d.recording ?? {}) };
                      if (trimmed === null) {
                        if (d[field]) nextRec[field] = '';
                        else delete nextRec[field];
                      } else {
                        nextRec[field] = trimmed;
                      }
                      const hasAny = Object.values(nextRec).some((v) => v !== undefined && v !== null);
                      nextDraft = { ...d, recording: hasAny ? nextRec : undefined };
                      return nextDraft;
                    });
                    flushImmediate(nextDraft);
                  }}
                />
              </div>
            </>
          ) : null}

          <div
            id="settings-panel-capture"
            className="settings-panel"
            role="tabpanel"
            aria-labelledby="settings-tab-capture"
            hidden={currentTab !== 'capture'}
            tabIndex={0}
          >
            {panelHead('capture')}
            {platform.recording && (
              <>
                <section className="settings-section">
                  <h3>{t('settings.capture.title')}</h3>
                  <SettingChoices<CaptureMode>
                    id="capture-mode"
                    label={t('settings.capture.mode')}
                    value={draft.mode}
                    describedBy="capture-mode-help"
                    options={[
                      { value: 'GameDetection', label: platform.portal_capture ? t('settings.capture.selectedWindow') : t('settings.capture.games') },
                      {
                        value: platform.os === 'windows' ? 'ScreenCapture' : 'ActiveWindow',
                        label: platform.os === 'windows' ? t('settings.capture.screen') : t('settings.capture.activeWindow'),
                        disabled: platform.portal_capture,
                      },
                    ]}
                    onChange={(mode) => updateDraft((d) => ({ ...d, mode }))}
                  />
                  <p id="capture-mode-help" className="capture-mode-help">
                    {platform.portal_capture ? t('settings.capture.helpPortal') : draft.mode === 'GameDetection'
                      ? t('settings.capture.helpGames')
                      : platform.os === 'windows'
                        ? t('settings.capture.helpScreen')
                        : t('settings.capture.helpWindow')}
                  </p>
                  {platform.portal_capture && <button
                    type="button"
                    className="btn-secondary"
                    onClick={() => {
                      setCaptureError(null);
                      void selectCaptureSource().catch((error: unknown) => setCaptureError(String(error)));
                    }}
                  >
                    {t('settings.capture.chooseWindow')}
                  </button>}
                  {captureError && <p className="audio-routing-note" role="alert">{captureError}</p>}
                </section>

                {!platform.portal_capture && (() => {
                  const gamesOpen = gamesExpanded ?? draft.games.length <= 10;
                  const query = gamesQuery.trim().toLowerCase();
                  const visibleGames = query
                    ? draft.games.filter((g) => `${prettyGameName(g)} ${g}`.toLowerCase().includes(query))
                    : draft.games;
                  return (
                  <section className="settings-section">
                    <h3>
                      <button
                        type="button"
                        className="games-collapse-toggle"
                        aria-expanded={gamesOpen}
                        onClick={() => setGamesExpanded(!gamesOpen)}
                      >
                        {gamesOpen ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
                        {t('settings.games.title', { count: draft.games.length })}
                      </button>
                    </h3>
                    {gamesOpen && (
                      <>
                        {draft.games.length > 10 && (
                          <div className="field-row games-search">
                            <input
                              type="search"
                              aria-label={t('settings.games.searchPlaceholder')}
                              placeholder={t('settings.games.searchPlaceholder')}
                              value={gamesQuery}
                              onChange={(event) => setGamesQuery(event.target.value)}
                            />
                          </div>
                        )}
                        <div className="games-chips games-chips-scroll">
                          {visibleGames.map((g) => {
                            const icon = iconForGameLabel(draft.game_icons, g);
                            return (
                            <span key={g} className="game-chip" title={g}>
                              {icon && <img className="game-chip-icon" src={icon} alt="" width={16} height={16} />}
                              {prettyGameName(g)}
                              <button
                                type="button"
                                title={t('settings.games.remove', { game: g })}
                                aria-label={t('settings.games.remove', { game: g })}
                                onClick={() =>
                                  updateDraft((d) => ({
                                    ...d,
                                    games: d.games.filter((x) => x !== g),
                                  }))
                                }
                              >
                                <X size={12} />
                              </button>
                            </span>
                            );
                          })}
                          {visibleGames.length === 0 && (
                            <p className="capture-mode-help" role="status">{t('settings.games.noMatches')}</p>
                          )}
                        </div>
                      </>
                    )}
                    <GamePicker
                      games={draft.games}
                      onAdd={(exe, icon) => updateDraft((d) => {
                        const games = d.games.some((game) => game.toLowerCase() === exe.toLowerCase())
                          ? d.games
                          : [...d.games, exe];
                        const gameIcons = icon
                          ? { ...(d.game_icons ?? {}), [exe.toLowerCase()]: icon }
                          : d.game_icons;
                        return { ...d, games, game_icons: gameIcons };
                      })}
                    />
                  </section>
                  );
                })()}
              </>
            )}
              </div>
              <div
                id="settings-panel-performance"
                className="settings-panel"
                role="tabpanel"
                aria-labelledby="settings-tab-performance"
                hidden={currentTab !== 'performance'}
                tabIndex={0}
              >
                {panelHead('performance')}
                {(() => {
                  const comma = (draft.language ?? config.language) === 'pt-BR';
                  const quality = draft.quality ?? 'balanced';
                  const nativeH = Math.round(window.screen.height * (window.devicePixelRatio || 1)) || 1080;
                  const outH = perf?.out_height || (draft.height > 0 ? draft.height : nativeH);
                  const outW = perf?.out_width || assumedWidth(outH);
                  const targetBps = targetBitrateBps(outW, outH, draft.fps, quality);
                  // The live measured-vs-target line compares against the saved
                  // config in force, not the unsaved draft.
                  const liveTargetBps = perf
                    ? targetBitrateBps(perf.out_width, perf.out_height, config.fps, config.quality ?? 'balanced')
                    : targetBps;
                  const clipBytes = estimateClipBytes(targetBps, draft.buffer_secs);
                  const ctrlvBytes = draft.share_target_mb > 0
                    ? Math.min(clipBytes, draft.share_target_mb * 1_000_000)
                    : clipBytes;
                  const approx = perf ? '' : '~';
                  const appBytes = perf?.process_memory_bytes != null
                    ? perf.process_memory_bytes - perf.buffer_bytes
                    : null;
                  return (
                    <>
                      {perf ? (
                        <section className="settings-section">
                          <h3>{t('settings.perf.live')}</h3>
                          <div className="settings-grid">
                            <div className="field-group">
                              <span>{t('settings.perf.recorder')}</span>
                              <strong>
                                {perf.process_memory_bytes != null ? formatMB(perf.process_memory_bytes, comma) : '—'}
                                {appBytes != null
                                  ? ` (${t('settings.perf.app')} ${appBytes > 0 ? `~${formatMB(appBytes, comma)}` : '—'} + ${t('settings.perf.buffer')} ${formatMB(perf.buffer_bytes, comma)})`
                                  : ''}
                              </strong>
                            </div>
                            <div className="field-group">
                              <span>{t('settings.perf.buffer')}</span>
                              <strong>
                                {formatMB(perf.buffer_bytes, comma)} / {formatMB(perf.buffer_max_bytes, comma)}
                                {` · ${formatSecs(perf.buffer_secs_held, comma)}s ${t('settings.perf.of')} ${config.buffer_secs}s`}
                              </strong>
                              <div className="perf-bar" role="progressbar" aria-valuemin={0} aria-valuemax={100}
                                aria-valuenow={Math.round((perf.buffer_bytes / Math.max(1, perf.buffer_max_bytes)) * 100)}>
                                <div style={{ width: `${Math.min(100, (perf.buffer_bytes / Math.max(1, perf.buffer_max_bytes)) * 100)}%` }} />
                              </div>
                            </div>
                            <div className="field-group">
                              <span>{t('settings.perf.encoder')}</span>
                              <strong>
                                {perf.encoder_name}
                                {` · ${perf.measured_bitrate_bps != null ? formatMbps(perf.measured_bitrate_bps, comma) : '—'} (${t('settings.perf.target')} ${formatMbps(liveTargetBps, comma)})`}
                              </strong>
                            </div>
                            <div className="field-group">
                              <span>{t('settings.perf.dropped')}</span>
                              <strong>{perf.dropped_frames}</strong>
                            </div>
                          </div>
                        </section>
                      ) : (
                        <p className="settings-description" role="status">{t('settings.perf.offline')}</p>
                      )}
                      <section className="settings-section">
                        <h3>{t('settings.perf.estimates')}</h3>
                        <div className="settings-grid">
                          <div className="field-group">
                            <span>{t('settings.perf.clipEstimate')}</span>
                            <strong>{approx}{formatMB(clipBytes, comma)}</strong>
                          </div>
                          <div className="field-group">
                            <span>{t('settings.perf.ctrlvEstimate')}</span>
                            <strong>{approx}{formatMB(ctrlvBytes, comma)}</strong>
                          </div>
                        </div>
                        <p className="settings-description">{t('settings.perf.tip')}</p>
                      </section>
                    </>
                  );
                })()}
              </div>

          <div
            id="settings-panel-library"
            className="settings-panel"
            role="tabpanel"
            aria-labelledby="settings-tab-library"
            hidden={currentTab !== 'library'}
            tabIndex={0}
          >
            {panelHead('library')}
            {!platform.recording && (
              <p className="capture-mode-help" role="status">
                {t('settings.libraryPreview')}
              </p>
            )}
            {clipsFolderSection}
            <section className="settings-section">
              <div className="field-group">
                <label htmlFor="share-target">{t('settings.shareTarget')}</label>
                <select
                  id="share-target"
                  value={draft.share_target_mb}
                  onChange={(e) =>
                    updateDraft((d) => ({ ...d, share_target_mb: Number(e.target.value) }))
                  }
                >
                  <option value={19}>{t('settings.shareTarget.discord')}</option>
                  <option value={49}>{t('settings.shareTarget.whatsapp')}</option>
                  <option value={0}>{t('settings.shareTarget.unlimited')}</option>
                </select>
                <div style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>
                  {t('settings.shareTarget.help')}
                </div>
              </div>
            </section>
          </div>

          <div
            id="settings-panel-appearance"
            className="settings-panel"
            role="tabpanel"
            aria-labelledby="settings-tab-appearance"
            hidden={currentTab !== 'appearance'}
            tabIndex={0}
          >
            {panelHead('appearance')}
            <section className="settings-section appearance-section">
              <fieldset className="theme-picker">
                <legend>{t('settings.theme')}</legend>
                <div className="theme-options">
                  {(
                    [
                      { value: 'system', label: t('settings.theme.system'), icon: Monitor },
                      { value: 'light', label: t('settings.theme.light'), icon: Sun },
                      { value: 'dark', label: t('settings.theme.dark'), icon: Moon },
                    ] as const
                  ).map(({ value, label, icon: Icon }) => (
                    <label
                      className={`theme-option ${themePreference === value ? 'selected' : ''}`}
                      key={value}
                    >
                      <input
                        type="radio"
                        name="theme"
                        value={value}
                        checked={themePreference === value}
                        onChange={() => onThemeChange(value)}
                      />
                      <Icon size={17} aria-hidden="true" />
                      <span>{label}</span>
                    </label>
                  ))}
                </div>
              </fieldset>
              <p className="appearance-help">
                {t('settings.theme.help')}
              </p>
              <div className="field-group">
                <label htmlFor="ui-language">{t('settings.language')}</label>
                <select
                  id="ui-language"
                  value={draft.language ?? 'pt-BR'}
                  onChange={(e) => {
                    const language = e.target.value as Language;
                    updateDraft((d) => ({ ...d, language }));
                    setLanguage(language);
                  }}
                >
                  <option value="pt-BR">Português (Brasil)</option>
                  <option value="en">English</option>
                </select>
                <div style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>
                  {t('settings.language.help')}
                </div>
              </div>
              <div className="field-group">
                <span id="accent-label">{t('settings.accent')}</span>
                <div className="accent-options" role="group" aria-labelledby="accent-label">
                  {ACCENT_PRESETS.map((preset) => (
                    <button
                      key={preset.value}
                      type="button"
                      className={`accent-swatch ${normalizeAccent(draft.accent_color) === preset.value ? 'selected' : ''}`}
                      style={{ '--swatch': preset.value } as CSSProperties}
                      aria-label={t(preset.nameKey)}
                      aria-pressed={normalizeAccent(draft.accent_color) === preset.value}
                      onClick={() => {
                        updateDraft((d) => ({ ...d, accent_color: preset.value }));
                        applyAccentColor(preset.value);
                      }}
                    />
                  ))}
                  <label className="accent-custom">
                    <input
                      type="color"
                      aria-label={t('settings.accent.custom')}
                      value={normalizeAccent(draft.accent_color)}
                      onChange={(e) => {
                        const accent_color = e.target.value;
                        updateDraft((d) => ({ ...d, accent_color }));
                        applyAccentColor(accent_color);
                      }}
                    />
                    {t('settings.accent.custom')}
                  </label>
                </div>
                <div style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>
                  {t('settings.accent.help')}
                </div>
              </div>
            </section>
          </div>

          <div
            id="settings-panel-startup"
            className="settings-panel"
            role="tabpanel"
            aria-labelledby="settings-tab-startup"
            hidden={currentTab !== 'startup'}
            tabIndex={0}
          >
            {panelHead('startup')}
            {platform.recording && (
              <section className="settings-section">
                <div className="toggle-row">
                  <div>
                    <div style={{ fontWeight: 600 }}>{t('settings.startClipper')}</div>
                    <div style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>
                      {t('settings.startClipper.help')}
                    </div>
                  </div>
                  <button
                    type="button"
                    className={`switch-btn ${draft.start_clipper_on_launch ? 'on' : ''}`}
                    onClick={() =>
                      updateDraft((d) => ({
                        ...d,
                        start_clipper_on_launch: !d.start_clipper_on_launch,
                      }))
                    }
                    aria-pressed={draft.start_clipper_on_launch}
                    aria-label={t('settings.startClipper')}
                  >
                    <span className="switch-thumb" />
                  </button>
                </div>
                {platform.autostart && (
                <div className="toggle-row">
                  <div>
                    <div style={{ fontWeight: 600 }}>
                      {platform.os === 'windows' ? t('settings.startup.windows') : t('settings.startup.login')}
                    </div>
                    <div style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>
                      {t('settings.startup.help')}
                    </div>
                  </div>
                  <button
                    type="button"
                    className={`switch-btn ${draft.start_with_windows ? 'on' : ''}`}
                    onClick={() =>
                      updateDraft((d) => ({
                        ...d,
                        start_with_windows: !d.start_with_windows,
                      }))
                    }
                    aria-pressed={draft.start_with_windows}
                    aria-label={platform.os === 'windows' ? t('settings.startup.ariaWindows') : t('settings.startup.ariaLogin')}
                  >
                    <span className="switch-thumb" />
                  </button>
                </div>
                )}
                {platform.os === 'windows' && (
                <div className="toggle-row">
                  <div>
                    <div style={{ fontWeight: 600 }}>{t('settings.startup.admin')}</div>
                    <div style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>
                      {t('settings.startup.adminHelp')}
                    </div>
                  </div>
                  <button
                    type="button"
                    className={`switch-btn ${draft.open_as_administrator ? 'on' : ''}`}
                    onClick={() =>
                      updateDraft((d) => ({
                        ...d,
                        open_as_administrator: !(d.open_as_administrator ?? false),
                      }))
                    }
                    aria-pressed={draft.open_as_administrator ?? false}
                    aria-label={t('settings.startup.adminAria')}
                  >
                    <span className="switch-thumb" />
                  </button>
                </div>
                )}
              </section>
            )}
          </div>

          <div
            id="settings-panel-notifications"
            className="settings-panel"
            role="tabpanel"
            aria-labelledby="settings-tab-notifications"
            hidden={currentTab !== 'notifications'}
            tabIndex={0}
          >
            {panelHead('notifications')}
            {platform.clip_notifications && (
              <section className="settings-section">
                <div className="toggle-row">
                  <div>
                    <div style={{ fontWeight: 600 }}>{t('settings.notify')}</div>
                    <div style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>
                      {t('settings.notify.help2')}
                    </div>
                  </div>
                  <button
                    type="button"
                    className={`switch-btn ${draft.notify_on_clip_saved ? 'on' : ''}`}
                    onClick={() =>
                      updateDraft((d) => ({
                        ...d,
                        notify_on_clip_saved: !d.notify_on_clip_saved,
                      }))
                    }
                    aria-pressed={draft.notify_on_clip_saved}
                    aria-label={t('settings.notify')}
                  >
                    <span className="switch-thumb" />
                  </button>
                </div>
                <div className="field-group">
                  <label htmlFor="clip-sound">{t('settings.clipSound')}</label>
                  <div style={{ display: 'flex', gap: 8 }}>
                    <select
                      id="clip-sound"
                      value={draft.clip_sound}
                      onChange={(e) => {
                        const sound = e.target.value as ClipSound;
                        updateDraft((d) => ({ ...d, clip_sound: sound }));
                        void previewClipSound(sound).catch(() => {});
                      }}
                    >
                      <option value="classic">{t('sound.classic')}</option>
                      <option value="click">{t('sound.click')}</option>
                      <option value="chime">{t('sound.chime')}</option>
                      <option value="bell">{t('sound.bell')}</option>
                      <option value="deep">{t('sound.deep')}</option>
                      <option value="none">{t('sound.none')}</option>
                    </select>
                    <button
                      type="button"
                      className="btn-ghost"
                      onClick={() => void previewClipSound(draft.clip_sound).catch(() => {})}
                    >
                      {t('common.preview')}
                    </button>
                  </div>
                  <div style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>
                    {t('settings.clipSound.help2')}
                  </div>
                </div>
                <div className="toggle-row">
                  <div>
                    <div style={{ fontWeight: 600 }}>{t('settings.overlay')}</div>
                    <div style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>
                      {t('settings.overlay.help')}
                    </div>
                  </div>
                  <button
                    type="button"
                    className={`switch-btn ${draft.overlay_enabled ? 'on' : ''}`}
                    onClick={() =>
                      updateDraft((d) => ({ ...d, overlay_enabled: !d.overlay_enabled }))
                    }
                    aria-pressed={draft.overlay_enabled}
                    aria-label={t('settings.overlay')}
                  >
                    <span className="switch-thumb" />
                  </button>
                </div>
                {draft.overlay_enabled && (
                  <>
                    <div className="field-group">
                      <label htmlFor="overlay-position">{t('settings.overlayPosition')}</label>
                      <select
                        id="overlay-position"
                        value={draft.overlay_position}
                        onChange={(e) =>
                          updateDraft((d) => ({
                            ...d,
                            overlay_position: e.target.value as OverlayPosition,
                          }))
                        }
                      >
                        <option value="top_left">{t('settings.overlay.topLeft')}</option>
                        <option value="top_right">{t('settings.overlay.topRight')}</option>
                        <option value="bottom_left">{t('settings.overlay.bottomLeft')}</option>
                        <option value="bottom_right">{t('settings.overlay.bottomRight')}</option>
                      </select>
                    </div>
                    <div className="field-group">
                      <label htmlFor="overlay-duration">{t('settings.overlayDuration')}</label>
                      <select
                        id="overlay-duration"
                        value={draft.overlay_duration_secs}
                        onChange={(e) =>
                          updateDraft((d) => ({
                            ...d,
                            overlay_duration_secs: Number(e.target.value),
                          }))
                        }
                      >
                        <option value={2}>{t('settings.overlay.seconds', { n: 2 })}</option>
                        <option value={3}>{t('settings.overlay.seconds', { n: 3 })}</option>
                        <option value={5}>{t('settings.overlay.seconds', { n: 5 })}</option>
                      </select>
                    </div>
                    <div className="toggle-row">
                      <div>
                        <div style={{ fontWeight: 600 }}>{t('settings.overlayThumb')}</div>
                      </div>
                      <button
                        type="button"
                        className={`switch-btn ${draft.overlay_show_thumbnail ? 'on' : ''}`}
                        onClick={() =>
                          updateDraft((d) => ({
                            ...d,
                            overlay_show_thumbnail: !d.overlay_show_thumbnail,
                          }))
                        }
                        aria-pressed={draft.overlay_show_thumbnail}
                        aria-label={t('settings.overlayThumb')}
                      >
                        <span className="switch-thumb" />
                      </button>
                    </div>
                    <div>
                      <button
                        type="button"
                        className="btn-ghost"
                        onClick={() => void previewOverlay().catch(() => {})}
                      >
                        {t('settings.overlayTest')}
                      </button>
                    </div>
                  </>
                )}
              </section>
            )}
          </div>

          <div
            id="settings-panel-support"
            className="settings-panel"
            role="tabpanel"
            aria-labelledby="settings-tab-support"
            hidden={currentTab !== 'support'}
            tabIndex={0}
          >
            {panelHead('support')}
            <section className="settings-section">
              <h3>{t('settings.feedback.title')}</h3>
              <div style={{ fontSize: 12, color: 'var(--ink-engraved)' }}>
                {t('settings.feedback.help')}
              </div>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                <button
                  type="button"
                  className="btn-primary"
                  onClick={() => void openWhatsAppFeedback('suggestion')}
                >
                  {t('settings.feedback.suggest')}
                </button>
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() => void openWhatsAppFeedback('bug')}
                >
                  {t('settings.feedback.report')}
                </button>
              </div>
              {feedbackError && (
                <div style={{ fontSize: 12, color: 'var(--danger-text)' }}>{feedbackError}</div>
              )}
            </section>

            <section className="settings-section">
              <h3>{t('settings.diagnostics')}</h3>
              <div style={{ fontSize: 12, color: 'var(--ink-engraved)' }}>
                {t('settings.diagnostics.help')}
              </div>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                <button
                  type="button"
                  className="btn-primary"
                  disabled={diagnosticsState === 'exporting'}
                  onClick={() => void onExportDiagnostics()}
                >
                  {diagnosticsState === 'exporting' ? t('settings.diagnostics.exporting') : t('settings.diagnostics.export')}
                </button>
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() => void revealConfigDir().catch(() => {})}
                >
                  {t('settings.diagnostics.openFolder')}
                </button>
              </div>
              {diagnosticsPath && (
                <div style={{ fontSize: 12, display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
                  <span>{t('settings.diagnostics.done', { path: diagnosticsPath })}</span>
                  <button
                    type="button"
                    className="btn-ghost"
                    onClick={() => void revealInExplorer(diagnosticsPath).catch(() => {})}
                  >
                    {t('settings.diagnostics.show')}
                  </button>
                </div>
              )}
              {diagnosticsError && (
                <div style={{ fontSize: 12, color: 'var(--danger-text)' }}>{diagnosticsError}</div>
              )}
              <div style={{ fontSize: 12, color: 'var(--ink-engraved)' }}>
                {t('settings.diagnostics.detectionHelp')}
              </div>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                <button
                  type="button"
                  className="btn-ghost"
                  disabled={detectionState === 'collecting'}
                  onClick={() => void onCopyDetectionDiagnostic()}
                >
                  {detectionState === 'collecting' ? t('settings.diagnostics.copyingDetection') : t('settings.diagnostics.copyDetection')}
                </button>
              </div>
              {detectionCopied && (
                <div style={{ fontSize: 12 }}>{t('settings.diagnostics.detectionCopied')}</div>
              )}
              {detectionError && (
                <div style={{ fontSize: 12, color: 'var(--danger-text)' }}>{detectionError}</div>
              )}
              {detectionText && (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                  <div style={{ fontSize: 12, color: 'var(--danger-text)' }}>
                    {t('settings.diagnostics.detectionManual')}
                  </div>
                  <textarea
                    readOnly
                    value={detectionText}
                    rows={10}
                    onFocus={(e) => e.currentTarget.select()}
                    style={{ width: '100%', fontSize: 11, fontFamily: 'monospace' }}
                  />
                </div>
              )}
            </section>

            <section className="settings-section">
              <h3>{t('settings.stats.title')}</h3>
              <div className="toggle-row">
                <div>
                  <div style={{ fontWeight: 600 }}>{t('settings.stats.toggle')}</div>
                  <div style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>
                    {t('settings.stats.help')}
                  </div>
                </div>
                <button
                  type="button"
                  className={`switch-btn ${draft.telemetry_enabled ? 'on' : ''}`}
                  onClick={() =>
                    // Saves through the normal config flow: save_config
                    // persists the file and sends ReloadConfig to the
                    // recorder, so turning this off stops the sending
                    // right away, with no restart and no new IPC.
                    updateDraft((d) => ({
                      ...d,
                      telemetry_enabled: !(d.telemetry_enabled ?? true),
                    }))
                  }
                  aria-pressed={draft.telemetry_enabled ?? true}
                  aria-label={t('settings.stats.toggle')}
                >
                  <span className="switch-thumb" />
                </button>
              </div>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() => void openStatsPrivacy()}
                >
                  <ExternalLink size={14} />
                  {t('settings.stats.privacy')}
                </button>
              </div>
              {statsLinkError && (
                <div style={{ fontSize: 12, color: 'var(--danger-text)' }}>{statsLinkError}</div>
              )}
            </section>

            {platform.os === 'macos' && platform.recording && currentTab === 'support' && <PermissionSettings />}
            <UpdateSettings updater={updater} />
          </div>
        </fieldset>
      </div>
      </div>

      <div className="modal-footer">
        {anyAudioNeedsReview && currentTab !== reviewTab && (
          <button
            type="button"
            className="btn-ghost settings-review"
            onClick={() => {
              changeTab(reviewTab);
              document.getElementById(`settings-tab-${reviewTab}`)?.focus();
            }}
          >
            {t('settings.reviewAudio')}
          </button>
        )}
        {saveStatus === 'error' && saveError && (
          <div className="settings-save-error-banner" role="alert">
            <strong>{t('settings.saveError')}</strong>
            <span>{saveError}</span>
          </div>
        )}
        {closeDiscardWarning && (
          <div className="settings-save-error-banner" role="alert">
            <span>{t('settings.closeDiscardWarning')}</span>
            <button
              type="button"
              className="btn-danger btn-compact"
              onClick={onClose}
            >
              {t('settings.closeDiscardConfirm')}
            </button>
            <button
              type="button"
              className="btn-ghost btn-compact"
              onClick={() => setCloseDiscardWarning(false)}
            >
              {t('common.cancel')}
            </button>
          </div>
        )}
        <div className="settings-save-status" aria-live="polite">
          {anyAudioNeedsReview ? (
            <span className="settings-save-indicator error">{t('settings.fixAudio')}</span>
          ) : saveStatus === 'saving' ? (
            <span className="settings-save-indicator saving">
              <span className="settings-spinner" aria-hidden="true" />
              {t('settings.saving')}
            </span>
          ) : saveStatus === 'saved' && JSON.stringify(draft) === lastSavedJsonRef.current ? (
            <span className={`settings-save-indicator saved${savedFading ? ' fading' : ''}`}>
              {t('settings.saved')}
            </span>
          ) : saveStatus === 'error' ? (
            <span className="settings-save-indicator error">
              {t('settings.saveError')} ·{' '}
              <button
                type="button"
                className="settings-retry-btn"
                onClick={() => void runSave(draftRef.current, true)}
              >
                {t('common.retry')}
              </button>
            </span>
          ) : null}
        </div>
      </div>
    </Modal>
  );
}
