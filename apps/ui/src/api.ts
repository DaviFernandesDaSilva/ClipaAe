import { Channel, convertFileSrc, invoke } from '@tauri-apps/api/core';
import { activeLocale, translate } from './i18n';
import type { CropRect } from './components/CropControls';
import type {
  AudioDeviceInfo,
  ApplicationAudioOptions,
  CaptureApplication,
  ClipQuery,
  ClipRecord,
  ClipSound,
  Config,
  Language,
  MacosPermissions,
  PermissionKind,
  RecorderStatus,
} from './types';

export const isTauriEnv = (): boolean =>
  typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

export const mediaUrl = (filePath: string): string =>
  filePath ? (isTauriEnv() ? convertFileSrc(filePath) : filePath) : '';

export const getRecorderStatus = (): Promise<RecorderStatus | null> =>
  invoke<RecorderStatus | null>('get_recorder_status');

export const startRecorder = (): Promise<void> =>
  invoke<void>('start_recorder');

export const stopRecorder = (): Promise<void> =>
  invoke<void>('stop_recorder');

export const triggerSaveClip = (): Promise<void> =>
  invoke<void>('trigger_save_clip');

export const previewClipSound = (sound: ClipSound): Promise<void> =>
  invoke<void>('preview_clip_sound', { sound });

export const previewOverlay = (): Promise<void> => invoke<void>('preview_overlay');

export const addGameToRecorder = (exe: string): Promise<void> =>
  invoke<void>('add_game_to_recorder', { exe });

export const ignoreGameInRecorder = (exe: string): Promise<void> =>
  invoke<void>('ignore_game_in_recorder', { exe });

export const restartAsAdministrator = (): Promise<void> =>
  invoke<void>('restart_as_administrator');

export const ignoreAdminGameInRecorder = (ignoreKey: string): Promise<void> =>
  invoke<void>('ignore_admin_game_in_recorder', { ignoreKey });

/**
 * Legacy recorder builds surface a blocked clip publish as a raw OS error
 * ("publishing replay MP4: Acesso negado. (os error 5)"). The UI never shows
 * that text; it translates it into the human publish-blocked message.
 */
export const isLegacyPublishError = (error?: string | null): boolean =>
  !!error &&
  (/publishing replay mp4/i.test(error) ||
    (/os error 5/i.test(error) && /(acesso negado|access is denied)/i.test(error)));

export const setScreenRecording = (enabled: boolean): Promise<void> =>
  invoke<void>('set_screen_recording', { enabled });

export const pauseScreenRecording = (paused: boolean): Promise<void> =>
  invoke<void>('pause_screen_recording', { paused });

export const listAudioDevices = (): Promise<AudioDeviceInfo[]> =>
  invoke<AudioDeviceInfo[]>('list_audio_devices');

export const listAudioApplications = (): Promise<ApplicationAudioOptions> =>
  invoke<ApplicationAudioOptions>('list_audio_applications');

export const listCaptureApplications = (): Promise<CaptureApplication[]> =>
  invoke<CaptureApplication[]>('list_capture_applications');

export const pickGameExecutable = (): Promise<string | null> =>
  invoke<string | null>('pick_game_executable');

export const selectCaptureSource = (): Promise<void> => invoke<void>('select_capture_source');

export const getConfig = (): Promise<Config> =>
  invoke<Config>('get_config');

export const saveConfig = (cfg: Config): Promise<void> =>
  invoke<void>('save_config', { cfg });

export const pickClipsFolder = (current?: string | null): Promise<string | null> =>
  invoke<string | null>('pick_clips_folder', { current: current ?? null });

export const syncAndListClips = (query: ClipQuery): Promise<ClipRecord[]> =>
  invoke<ClipRecord[]>('sync_and_list_clips', { query });

export const toggleFavorite = (id: string, favorite: boolean): Promise<void> =>
  invoke<void>('toggle_favorite', { id, favorite });

export const markClipSeen = (id: string): Promise<void> =>
  invoke<void>('mark_clip_seen', { id });

export const markAllClipsSeen = (): Promise<void> =>
  invoke<void>('mark_all_clips_seen');

export const updateClipDetails = (
  id: string,
  title: string,
  tag: string,
  description: string,
): Promise<void> =>
  invoke<void>('update_clip_details', { id, title, tag, description });

export const deleteClip = (id: string): Promise<void> =>
  invoke<void>('delete_clip', { id });

export const getClipWaveforms = (id: string): Promise<number[][]> =>
  invoke<number[][]>('get_clip_waveforms', { id });

export const getClipAudioTracks = (id: string): Promise<string[]> =>
  invoke<string[]>('get_clip_audio_tracks', { id });

const progressChannel = (onProgress?: (percent: number) => void) => {
  const channel = new Channel<number>();
  channel.onmessage = (percent) => onProgress?.(percent);
  return channel;
};

export const trimClip = (
  id: string,
  startSecs: number,
  endSecs: number,
  mutedTracks: boolean[],
  trackVolumes: number[],
  onProgress?: (percent: number) => void,
): Promise<ClipRecord> =>
  invoke<ClipRecord>('trim_clip_cmd', {
    id,
    startSecs,
    endSecs,
    mutedTracks,
    trackVolumes,
    onProgress: progressChannel(onProgress),
  });

export const exportVertical = (
  id: string,
  blurBg: boolean,
  startSecs: number | null,
  endSecs: number | null,
  mutedTracks: boolean[],
  trackVolumes: number[],
  crop?: CropRect,
  onProgress?: (percent: number) => void,
): Promise<ClipRecord> =>
  invoke<ClipRecord>('export_vertical_cmd', {
    id,
    blurBg,
    crop: crop ? [crop.x, crop.y, crop.width, crop.height] : null,
    startSecs,
    endSecs,
    mutedTracks,
    trackVolumes,
    onProgress: progressChannel(onProgress),
  });

export const buildMontage = (
  ids: string[],
  title: string,
  onProgress?: (percent: number) => void,
): Promise<ClipRecord> =>
  invoke<ClipRecord>('build_montage_cmd', { ids, title, onProgress: progressChannel(onProgress) });

export const copyClipToClipboard = (
  id: string,
  startSecs?: number,
  endSecs?: number,
  mutedTracks?: boolean[],
  trackVolumes?: number[],
  onProgress?: (percent: number) => void,
): Promise<number> =>
  invoke<number>('copy_clip_to_clipboard', {
    id, startSecs, endSecs, mutedTracks, trackVolumes,
    onProgress: progressChannel(onProgress),
  });

export const revealInExplorer = (path: string): Promise<void> =>
  invoke<void>('reveal_in_explorer', { path });

export const openExternalUrl = async (url: string): Promise<void> => {
  const { openUrl } = await import('@tauri-apps/plugin-opener');
  await openUrl(url);
};

export const exportDiagnostics = (): Promise<string | null> =>
  invoke<string | null>('export_diagnostics');

export const getDetectionDiagnostic = (): Promise<string> =>
  invoke<string>('get_detection_diagnostic');

export const revealConfigDir = (): Promise<void> =>
  invoke<void>('reveal_config_dir');

export function formatDuration(ms: number): string {
  const total = Math.max(0, Math.round(ms / 1000));
  const m = Math.floor(total / 60);
  const s = total % 60;
  return `${m}:${String(s).padStart(2, '0')}`;
}

export function formatTimecode(secs: number): string {
  const clamped = Math.max(0, secs);
  const m = Math.floor(clamped / 60);
  const s = Math.floor(clamped % 60);
  const tenths = Math.floor((clamped - Math.floor(clamped)) * 10);
  return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}.${tenths}`;
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toFixed(1)} KB`;
  const mb = kb / 1024;
  if (mb < 1024) return `${mb.toFixed(1)} MB`;
  return `${(mb / 1024).toFixed(2)} GB`;
}

const tr = (key: string, vars?: Record<string, string | number>): string =>
  translate(activeLocale() as Language, key as Parameters<typeof translate>[1], vars);

export function formatRelativeAge(unixSecs: number): string {
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - unixSecs);
  if (diff < 60) return tr('dates.justNow');
  if (diff < 3600) return tr('dates.minutesAgo', { count: Math.floor(diff / 60) });
  if (diff < 86400) return tr('dates.hoursAgo', { count: Math.floor(diff / 3600) });
  const days = Math.floor(diff / 86400);
  if (days === 1) return tr('dates.yesterday');
  if (days < 7) return tr('dates.daysAgo', { count: days });
  return new Date(unixSecs * 1000).toLocaleDateString(activeLocale(), {
    month: 'short',
    day: 'numeric',
  });
}

export function dateGroupLabel(unixSecs: number): string {
  const d = new Date(unixSecs * 1000);
  const now = new Date();
  const startOf = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const daysDiff = Math.round((startOf(now) - startOf(d)) / 86_400_000);
  if (daysDiff === 0) return tr('dates.today');
  if (daysDiff === 1) return tr('dates.yesterdayGroup');
  return d.toLocaleDateString(activeLocale(), { weekday: 'short', month: 'short', day: 'numeric' });
}

export function formatDateTime(unixSecs: number): string {
  return new Date(unixSecs * 1000).toLocaleString(activeLocale(), {
    month: 'short',
    day: 'numeric',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

export const getMacosPermissions = (): Promise<MacosPermissions> =>
  invoke<MacosPermissions>('get_macos_permissions');

export const requestMacosPermission = (kind: PermissionKind): Promise<MacosPermissions> =>
  invoke<MacosPermissions>('request_macos_permission', { kind });

export const openMacosPrivacySettings = (kind: PermissionKind): Promise<void> =>
  invoke<void>('open_macos_privacy_settings', { kind });

export const resetMacosPermissions = (): Promise<MacosPermissions> =>
  invoke<MacosPermissions>('reset_macos_permissions');

export const restartRecorder = (): Promise<void> => invoke<void>('restart_recorder');
