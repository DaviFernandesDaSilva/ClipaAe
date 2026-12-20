import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Page } from '@playwright/test';
import type { AdminGameStatus, CaptureApplication, ClipRecord, Config, DetectionStatus, PerfStats, PublishBlocked, RecorderStatus } from '../src/types';

export const config: Config = {
  mode: 'GameDetection',
  fps: 60,
  height: 1080,
  quality: 'balanced',
  buffer_secs: 30,
  hotkey: 'Alt+S',
  audio_mode: 'Devices',
  game_audio_enabled: true,
  chat_application: null,
  audio_device: null,
  chat_device: 'default',
  mic_device: 'default',
  start_with_windows: false,
  open_as_administrator: false,
  ignored_admin_games: [],
  notify_on_clip_saved: true,
  clip_sound: 'classic',
  overlay_enabled: true,
  overlay_position: 'top_right',
  overlay_duration_secs: 3,
  overlay_show_thumbnail: true,
  stretch_mode: 'auto',
  share_target_mb: 19,
  clip_filename_pattern: 'ClipaAe_{jogo}_{hora}_{minuto}_{dia}_{mes}_{ano}',
  language: 'en',
  accent_color: '#c20114',
  start_clipper_on_launch: true,
  onboarding_done: true,
  clips_dir: 'C:\\Videos\\Encore',
  games: ['RocketLeague.exe', 'cs2.exe'],
  ignored_games: [],
  defaults_version: 1,
  telemetry_enabled: true,
  install_id: 'test-install-id',
  // Far-future version: the "What's new" modal never shows by default,
  // whatever the app version becomes. Specs override it when needed.
  last_seen_version: '999.0.0',
};
const now = Math.floor(Date.now() / 1000);
export const clips: ClipRecord[] = [
  'Overtime winner',
  'Off the backboard',
  'Last second save',
  'The perfect line',
  'One more lap',
  'Clean entry',
].map((title, index) => ({
  id: String(index + 1),
  title,
  game: index < 3 ? 'Rocket League' : 'Assetto Corsa',
  tag: index === 0 ? 'Overtime' : '',
  description: '',
  favorite: index === 0,
  path: '/fixtures/replay.mp4',
  thumb_path: `/fixtures/replay-${index}.jpg`,
  duration_ms: 30_000,
  width: 1920,
  height: 1080,
  fps: 60,
  audio_tracks: 3,
  size_bytes: 26_000_000 + index * 2_000_000,
  created_at: now - index * 60,
  seen: true,
}));

declare global {
  interface Window {
    __uiCalls: { command: string; args: Record<string, any> }[];
    __TAURI_INTERNALS__: {
      metadata: { currentWindow: { label: string } };
      convertFileSrc: (path: string) => string;
      invoke: (command: string, args?: Record<string, any>) => Promise<any>;
      transformCallback: (callback: (...args: any[]) => void, once?: boolean) => number;
      unregisterCallback: (id: number) => void;
    };
  }
}

/** The bridge only exists inside the test browser. Nothing is added to app code. */
export async function mockDesktop(
  page: Page,
  options: { platform?: 'windows' | 'macos' | 'linux'; updates?: boolean; nativeRecording?: boolean; wayland?: boolean; audioApplications?: string[]; empty?: boolean; offline?: boolean; update?: string; updateCheckError?: boolean; updateInstallError?: boolean; updateManualFallback?: boolean; unseen?: number;
    captureApplications?: CaptureApplication[]; captureApplicationsError?: boolean; pickedGame?: string | null;
    shareError?: boolean; shareDelay?: number; recorderDelay?: number; permissions?: Record<string, unknown>;
    audioTracks?: string[]; captureDelay?: number; recordingStartDelay?: number; config?: Partial<Config>; perf?: PerfStats | null; flipStatusError?: string; undetectedGame?: string; idle?: boolean; statusDropsAfter?: number; clips?: ClipRecord[]; screenTarget?: string;
    adminGame?: AdminGameStatus | null; elevated?: boolean; adminRestartCancelled?: boolean; publishBlocked?: PublishBlocked | null; configProblem?: string; storageProblem?: string; statusError?: string; configErrorOnce?: boolean; clipsErrorOnce?: boolean;
    detectionDiagnostic?: string; detectionDiagnosticError?: boolean; detection?: DetectionStatus | null } = {},
) {
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.route('**/fixtures/**', async (route) => {
    const isVideo = route.request().url().endsWith('.mp4');
    if (process.env.ENCORE_TEST_MEDIA_DIR) {
      const filename = isVideo
        ? 'replay.mp4'
        : `replay-frame-${/replay-(\d)/.exec(route.request().url())?.[1] ?? 0}.jpg`;
      await route.fulfill({
        body: readFileSync(join(process.env.ENCORE_TEST_MEDIA_DIR, filename)),
        contentType: isVideo ? 'video/mp4' : 'image/jpeg',
      });
    } else if (isVideo) await route.fulfill({ status: 204 });
    else
      await route.fulfill({
        contentType: 'image/svg+xml',
        body: '<svg xmlns="http://www.w3.org/2000/svg" width="640" height="360"><rect width="640" height="360" fill="#26373f"/><path d="M0 310 270 170 640 230" fill="none" stroke="#bfd5e2" stroke-width="12"/><circle cx="360" cy="190" r="22" fill="#c20114"/></svg>',
      });
  });
  await page.addInitScript(
    ({ initialClips, initialConfig, options }) => {
      let records = options.empty ? [] : initialClips.map((c, i) => ({ ...c, seen: i >= (options.unseen ?? 0) }));
      let cfg = initialConfig;
      let status: RecorderStatus | null = options.offline
        ? null
        : {
            state: options.idle ? 'Idle' : 'Recording',
            target: options.idle ? null : 'RocketLeague.exe',
            mode: cfg.mode,
            fps: cfg.fps,
            height: cfg.height,
            buffer_secs: cfg.buffer_secs,
            hotkey: cfg.hotkey,
            last_clip: null,
            error: options.statusError ?? null,
            perf: options.perf ?? null,
            undetected_game: options.undetectedGame ?? null,
            elevated: options.elevated ?? false,
            admin_game: options.adminGame ?? null,
            publish_blocked: options.publishBlocked ?? null,
            config_problem: options.configProblem ?? null,
            storage_problem: options.storageProblem ?? null,
            detection: options.detection ?? null,
            ...(options.screenTarget
              ? { screen_recording: { state: 'Recording' as const, target: options.screenTarget, last_file: null, error: null, audio_warnings: [] } }
              : {}),
          };
      let permissions: Record<string, unknown> = {
        running: true, bundle_id: 'com.encore.recorder', app_name: 'Encore Recorder', screen: 'granted',
        microphone: 'granted', input_monitoring: 'granted', independent: true, adhoc_signature: false,
        signed_by: 'Encore Local Development', ...options.permissions,
      };
      window.__uiCalls = [];
      let statusCalls = 0;
      let configFailedOnce = false;
      let clipsFailedOnce = false;
      const captureApps = options.captureApplications ?? [
        { exe: 'RocketLeague.exe', title: 'Rocket League', memory_mb: 1400, fullscreen: true, big: true, icon: null },
        { exe: 'NewGame-Win64-Shipping.exe', title: 'My New Game', memory_mb: 900, fullscreen: false, big: true, icon: null },
        { exe: 'notepad.exe', title: 'Untitled - Notepad', memory_mb: 12, fullscreen: false, big: false, icon: null },
      ];
      window.__TAURI_INTERNALS__ = {
        transformCallback: () => 1,
        unregisterCallback: () => {},
        metadata: { currentWindow: { label: 'main' } },
        convertFileSrc: (path) => path,
        invoke: async (command, args = {}) => {
          window.__uiCalls.push({ command, args });
          switch (command) {
            case 'plugin:opener|open_url':
              return;
            case 'check_for_updates':
              if (options.updateCheckError) throw new Error('Network unavailable');
              return options.update ? { version: options.update, notes: 'Better capture and a smoother library.' } : null;
            case 'install_update':
              args.onProgress.onmessage({ phase: 'preparing' });
              await new Promise((resolve) => setTimeout(resolve, 200));
              if (options.updateInstallError) throw new Error('Update download failed');
              args.onProgress.onmessage({ phase: 'installing' });
              return !options.updateManualFallback;
            case 'plugin:window|set_theme':
            case 'plugin:window|set_background_color':
              return;
            case 'get_platform_capabilities': {
              const os = options.platform ?? 'windows';
              const recording = os === 'windows' || !!options.nativeRecording;
              return { os, recording, application_audio: recording, autostart: recording, updates: options.updates ?? os === 'windows', portal_capture: !!options.wayland, clip_notifications: os === 'windows' };
            }
            case 'get_config':
              if (options.configErrorOnce && !configFailedOnce) {
                configFailedOnce = true;
                throw new Error('Config file is unreadable');
              }
              return cfg;
            case 'get_recorder_status': {
              statusCalls += 1;
              if (options.statusDropsAfter !== undefined && statusCalls > options.statusDropsAfter) return null;
              if (options.flipStatusError && status) {
                status = { ...status, error: status.error ? null : options.flipStatusError };
              }
              return status;
            }
            case 'sync_and_list_clips': {
              // Fails until the spec flips __clipsRecovered, so an
              // incidental re-sync (language switch, poll) cannot
              // silently heal the failure before the assertion.
              if (options.clipsErrorOnce && !(globalThis as any).__clipsRecovered) {
                throw new Error('Clips folder is unavailable');
              }
              const q = args.query;
              const result = records.filter(
                (c) =>
                  (!q.game || c.game === q.game) &&
                  (!q.favorites_only || c.favorite) &&
                  `${c.title} ${c.game} ${c.tag}`
                    .toLowerCase()
                    .includes(q.search.toLowerCase()),
              );
              return result.sort((a, b) =>
                q.sort === 'Oldest'
                  ? a.created_at - b.created_at
                  : q.sort === 'Longest'
                    ? b.duration_ms - a.duration_ms
                    : q.sort === 'FavoritesFirst'
                      ? Number(b.favorite) - Number(a.favorite)
                      : b.created_at - a.created_at,
              );
            }
            case 'list_audio_devices':
              return [
                { name: 'Headphones', kind: 'Output', is_default: true },
                { name: 'USB microphone', kind: 'Input', is_default: true },
              ];
            case 'list_audio_applications':
              return { supported: true, executables: options.audioApplications ?? ['Chat.exe', 'TeamSpeak.exe', 'RocketLeague.exe'] };
            case 'select_capture_source': return;
            case 'list_capture_applications':
              if (options.captureApplicationsError) throw new Error('Window enumeration failed');
              return captureApps;
            case 'pick_game_executable':
              return options.pickedGame === undefined ? 'OfflineGame.exe' : options.pickedGame;
            case 'save_config':
              if (options.saveConfigError) throw new Error('Disk full while writing config');
              await new Promise((resolve) => setTimeout(resolve, 200));
              cfg = args.cfg;
              if (status)
                status = {
                  ...status,
                  mode: cfg.mode,
                  fps: cfg.fps,
                  height: cfg.height,
                  hotkey: cfg.hotkey,
                  buffer_secs: cfg.buffer_secs,
                };
              // The recorder reacts to a reloaded games list on its next
              // poll: a pending undetected game resolves once listed or
              // ignored, and an idle recorder starts buffering a listed
              // game that is already running.
              if (status?.admin_game) {
                const key = status.admin_game.ignore_key.toLowerCase();
                if ((cfg.ignored_admin_games ?? []).some((k: string) => k.toLowerCase() === key)) {
                  status = { ...status, admin_game: null };
                }
              }
              if (status?.undetected_game) {
                const pending = status.undetected_game.toLowerCase();
                const resolved = cfg.games.some((g: string) => g.toLowerCase() === pending)
                  || (cfg.ignored_games ?? []).some((g: string) => g.toLowerCase() === pending);
                if (resolved) status = { ...status, undetected_game: null };
              }
              if (status?.detection?.exe) {
                const detected = status.detection.exe.toLowerCase();
                if (cfg.games.some((g: string) => g.toLowerCase() === detected)) {
                  status = { ...status, detection: null };
                }
              }
              if (status && status.state === 'Idle' && cfg.mode === 'GameDetection') {
                const running = captureApps.find((app) => !app.window_missing && !app.minimized && cfg.games.some((g: string) => g.toLowerCase() === app.exe.toLowerCase()));
                if (running) status = { ...status, state: 'Recording', target: running.exe, undetected_game: null, detection: null };
              }
              return;
            case 'export_diagnostics':
              return 'C:\\Users\\Test\\Downloads\\clipaae-diagnostico-20261216-2330.zip';
            case 'get_detection_diagnostic':
              if (options.detectionDiagnosticError) throw new Error('Recorder is not running');
              return options.detectionDiagnostic ?? 'ClipaAe detection diagnostic\n[recorder]\ncs2.exe in games: true\n';
            case 'add_game_to_recorder':
              if (status) status = { ...status, undetected_game: null };
              cfg = { ...cfg, games: [...cfg.games, args.exe] };
              return;
            case 'ignore_game_in_recorder':
              if (status) status = { ...status, undetected_game: null };
              cfg = { ...cfg, ignored_games: [...(cfg.ignored_games ?? []), args.exe] };
              return;
            case 'restart_as_administrator':
              // Tauri rejects with the bare sentinel string on UAC cancel.
              if (options.adminRestartCancelled) throw 'admin_restart_cancelled';
              // Simulate the elevated successor taking over.
              if (status) status = { ...status, elevated: true, admin_game: null, publish_blocked: null };
              return;
            case 'ignore_admin_game_in_recorder':
              if (status?.admin_game?.ignore_key === args.ignoreKey) status = { ...status, admin_game: null };
              cfg = { ...cfg, ignored_admin_games: [...(cfg.ignored_admin_games ?? []), args.ignoreKey] };
              return;
            case 'preview_overlay':
              (window as any).__overlayPreviews = ((window as any).__overlayPreviews ?? 0) + 1;
              return;
            case 'reveal_config_dir':
            case 'reveal_in_explorer':
              return;
            case 'mark_clip_seen':
              records = records.map((c) => (c.id === args.id ? { ...c, seen: true } : c));
              return;
            case 'mark_all_clips_seen':
              records = records.map((c) => ({ ...c, seen: true }));
              return;
            case 'toggle_favorite':
              records = records.map((c) =>
                c.id === args.id ? { ...c, favorite: args.favorite } : c,
              );
              return;
            case 'update_clip_details':
              records = records.map((c) =>
                c.id === args.id
                  ? {
                      ...c,
                      title: args.title,
                      tag: args.tag,
                      description: args.description,
                    }
                  : c,
              );
              return;
            case 'delete_clip':
              records = records.filter((c) => c.id !== args.id);
              return;
            case 'get_clip_waveforms':
              return [0, 1, 2].map((track) =>
                Array.from(
                  { length: 300 },
                  (_, i) =>
                    0.1 +
                    Math.abs(Math.sin(i * 0.27 + track) * Math.cos(i * 0.07)) *
                      0.75,
                ),
              );
            case 'get_clip_audio_tracks':
              return options.audioTracks ?? [];
            case 'trim_clip_cmd':
            case 'export_vertical_cmd':
            case 'build_montage_cmd': {
              args.onProgress?.onmessage(42);
              await new Promise((resolve) => setTimeout(resolve, 250));
              args.onProgress?.onmessage(100);
              const clip = {
                ...records[0],
                id: `new-${records.length}`,
                title: args.title ?? 'Edited replay',
              };
              records = [clip, ...records];
              return clip;
            }
            case 'start_recorder':
              if (options.recorderDelay) await new Promise(resolve => setTimeout(resolve, options.recorderDelay));
              status = {
                state: 'Idle',
                target: null,
                ...cfg,
                last_clip: null,
                error: null,
              };
              return;
            case 'stop_recorder':
              if (options.recorderDelay) await new Promise(resolve => setTimeout(resolve, options.recorderDelay));
              status = null;
              return;
            case 'set_screen_recording': {
              // Starting a screen recording can launch a stopped recorder.
              status ??= { state: 'Idle', clipper_enabled: false, target: null, ...cfg, last_clip: null, error: null };
              status = {
                ...status,
                screen_recording: {
                  state: args.enabled ? (options.recordingStartDelay ? 'Starting' : 'Recording') : 'Saving',
                  last_file: null, error: null, audio_warnings: [],
                },
              };
              if (args.enabled && options.recordingStartDelay) setTimeout(() => {
                if (!status?.screen_recording || status.screen_recording.state !== 'Starting') return;
                status = { ...status, screen_recording: { ...status.screen_recording, state: 'Recording', audio_peaks: [16384, 0, 0] } };
              }, options.recordingStartDelay);
              if (!args.enabled) setTimeout(() => {
                if (!status?.screen_recording) return;
                const record = { ...initialClips[0], id: 'screen', title: 'Screen Recording', path: '/fixtures/screen.mp4' };
                records = [record, ...records];
                status = { ...status, screen_recording: { ...status.screen_recording, state: 'Idle', last_file: record.path } };
              }, 500);
              return;
            }
            case 'pause_screen_recording':
              if (status?.screen_recording) {
                status = { ...status, screen_recording: { ...status.screen_recording, state: args.paused ? 'Paused' : 'Recording' } };
              }
              return;
            case 'trigger_save_clip':
              if (status) {
                status = { ...status, state: 'Saving' };
                setTimeout(() => {
                  const clip = { ...initialClips[0], id: `capture-${records.length}`, title: 'New captured replay',
                    path: `/fixtures/capture-${records.length}.mp4`, created_at: Math.floor(Date.now() / 1000) };
                  records = [clip, ...records];
                  if (status) status = { ...status, state: 'Recording', last_clip: clip.path };
                }, options.captureDelay ?? 50);
              }
              return;
            case 'reveal_in_explorer':
              return;
            case 'copy_clip_to_clipboard':
              args.onProgress?.onmessage(42);
              if (options.shareDelay) await new Promise(resolve => setTimeout(resolve, options.shareDelay));
              args.onProgress?.onmessage(100);
              if (options.shareError) throw new Error('Share export failed');
              return;
            case 'get_macos_permissions':
              return permissions;
            case 'request_macos_permission':
              // Screen recording only applies after the recorder restarts.
              permissions = { ...permissions, [args.kind]: args.kind === 'screen' ? 'denied' : 'granted' };
              return permissions;
            case 'reset_macos_permissions':
              permissions = { ...permissions, screen: 'not_determined', microphone: 'not_determined', input_monitoring: 'not_determined' };
              return permissions;
            case 'restart_recorder':
              if (permissions.screen === 'denied') permissions = { ...permissions, screen: 'granted' };
              return;
            case 'open_macos_privacy_settings':
              return;
            case 'pick_clips_folder':
              return 'C:\\Videos\\New clips';
            default:
              throw new Error(`Unexpected test command: ${command}`);
          }
        },
      };
    },
    { initialClips: options.clips ?? clips, initialConfig: { ...config, ...options.config }, options },
  );
  await page.goto('/');
  return errors;
}
