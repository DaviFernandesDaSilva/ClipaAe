export type CaptureMode = 'GameDetection' | 'ScreenCapture' | 'ActiveWindow';
export type AudioMode = 'Devices' | 'Applications';
export type RecordingQuality = 'economy' | 'balanced' | 'high';

export interface RecordingProfile {
  fps?: number | null;
  height?: number | null;
  audio_mode?: AudioMode | null;
  game_audio_enabled?: boolean | null;
  game_application?: string | null;
  chat_application?: string | null;
  chat_off_fullscreen?: boolean | null;
  audio_device?: string | null;
  chat_device?: string | null;
  mic_device?: string | null;
  mic_gain_percent?: number | null;
}

export interface Config {
  mode: CaptureMode;
  fps: number;
  height: number;
  quality: RecordingQuality;
  recording_hotkey?: string;
  buffer_secs: number;
  hotkey: string;
  audio_mode: AudioMode;
  game_audio_enabled: boolean;
  game_application?: string | null;
  chat_application: string | null;
  chat_off_fullscreen?: boolean;
  audio_device: string | null;
  chat_device: string | null;
  mic_device: string | null;
  /** Microphone capture gain for new clips, in percent (100 = unchanged). */
  mic_gain_percent?: number;
  start_with_windows: boolean;
  notify_on_clip_saved: boolean;
  clip_sound: ClipSound;
  overlay_enabled: boolean;
  overlay_position: OverlayPosition;
  overlay_duration_secs: number;
  overlay_show_thumbnail: boolean;
  stretch_mode: 'auto' | 'always' | 'never';
  share_target_mb: number;
  clip_filename_pattern: string;
  language: Language;
  accent_color: string;
  start_clipper_on_launch: boolean;
  onboarding_done: boolean;
  clips_dir: string;
  games: string[];
  /** Executables the undetected-game prompt must never offer again. */
  ignored_games?: string[];
  /** Relaunch elevated on startup so admin games can be captured (Windows). */
  open_as_administrator?: boolean;
  /** Admin-game ignore keys the elevated-game banner must never offer again. */
  ignored_admin_games?: string[];
  game_icons?: Record<string, string>;
  /** Defaults-merge version; round-tripped so removed games stay removed. */
  defaults_version?: number;
  /** Last app version whose "What's new" notes were seen ('' = never). */
  last_seen_version?: string;
  /** Anonymous usage statistics opt-in; absent in older configs means on. */
  telemetry_enabled?: boolean;
  /** Random per-install code sent with the usage statistics. */
  install_id?: string;
  recording?: RecordingProfile;
}

export type ClipSound = 'classic' | 'click' | 'chime' | 'bell' | 'deep' | 'none';
export type OverlayPosition = 'top_left' | 'top_right' | 'bottom_left' | 'bottom_right';

export type Language = 'pt-BR' | 'en';

export type RecorderState = 'Idle' | 'Recording' | 'Saving';

export type TrackRole = 'game' | 'system' | 'chat' | 'microphone';

export type AudioSourceSpec =
  | { kind: 'process'; pid: number }
  | { kind: 'application'; exe: string }
  | { kind: 'loopback_device'; device: string | null }
  | { kind: 'capture_device'; device: string | null };

export interface TrackRouting {
  index: number;
  role: TrackRole;
  sources: AudioSourceSpec[];
  suppressed: boolean;
  reason: string | null;
}

/** The audio routing a capture session actually used (recorder status). */
export interface AudioRoutingInfo {
  target: 'window' | 'monitor';
  target_name: string | null;
  session: 'replay' | 'screen_recording';
  audio_mode: AudioMode;
  chat_off_fullscreen: boolean;
  chat_off_source: string;
  /** Track 0 already carried the voice chat in this session. */
  primary_contains_chat?: boolean;
  /** 'contained' | 'separate' | 'unknown'. */
  chat_containment?: string;
  /** 'window_owner' | 'foreground' | 'game_application' | 'none'. */
  known_game_source?: string;
  known_game_exe?: string | null;
  tracks: TrackRouting[];
  started_unix_ms: number;
  /** True when planned from config for the diagnostic (no session yet). */
  planned?: boolean;
}

export interface ClipTrackMetadata {
  i: number;
  role: string;
  source_kind: string;
  source: string;
  suppressed: boolean;
  reason: string | null;
}

/** Audio routing persisted inside a clip file; absent on older clips. */
export interface AudioClipMetadata {
  v: number;
  target: string;
  audio_mode: string;
  chat_off_fullscreen: boolean | null;
  chat_off_source: string;
  /** Track 0 already carried the voice chat when recorded. */
  primary_contains_chat?: boolean;
  /** 'contained' | 'separate' | 'unknown'. */
  chat_containment?: string;
  /** Where the known game process came from; 'none' = System. */
  known_game_source?: string;
  tracks: ClipTrackMetadata[];
}

export interface ScreenRecordingStatus {
  state: 'Idle' | 'Starting' | 'Recording' | 'Paused' | 'Saving';
  target?: string | null;
  capture_method?: string | null;
  last_file: string | null;
  error: string | null;
  audio_warnings: (string | null)[];
  audio_peaks?: number[];
  elapsed_ms?: number;
  shortcut_error?: string | null;
  audio_routing?: AudioRoutingInfo | null;
}

export interface PerfStats {
  buffer_bytes: number;
  buffer_max_bytes: number;
  buffer_secs_held: number;
  encoder_name: string;
  measured_bitrate_bps: number | null;
  dropped_frames: number;
  process_memory_bytes: number | null;
  out_width: number;
  out_height: number;
}

/** A game running elevated while ClipaAe is not: capture and hotkey cannot reach it. */
export interface AdminGameStatus {
  name: string;
  exe: string | null;
  /** True when elevation is inferred, not confirmed. */
  likely: boolean;
  ignore_key: string;
}

/** A clip whose MP4 could not be published into the clips folder (permission denied). */
export interface PublishBlocked {
  /** Where the clip was kept instead, when the recorder could save it elsewhere. */
  path?: string | null;
  likely_admin?: boolean;
  /** The save failed because the disk is full, not permissions. */
  disk_full?: boolean;
}

export interface RecorderStatus {
  state: RecorderState;
  clipper_enabled?: boolean;
  target: string | null;
  mode: CaptureMode;
  fps: number;
  height: number;
  buffer_secs: number;
  hotkey: string;
  last_clip: string | null;
  error: string | null;
  audio_warnings?: (string | null)[];
  screen_recording?: ScreenRecordingStatus;
  perf?: PerfStats | null;
  /** Executable of a fullscreen app that is not in the games list yet. */
  undetected_game?: string | null;
  /** True when the recorder process itself runs elevated. */
  elevated?: boolean;
  /** Elevated game the unelevated recorder cannot capture, if any. */
  admin_game?: AdminGameStatus | null;
  /** Clip publication blocked by folder permissions, if any. */
  publish_blocked?: PublishBlocked | null;
  /** Human-readable config problem (e.g. unreadable under mixed elevation). */
  config_problem?: string | null;
  /** Human-readable storage problem (e.g. clip database unreadable). */
  storage_problem?: string | null;
  /** Last capture-item creation failure, with its HRESULT, if any. */
  last_capture_error?: string | null;
  /** Named detection state when a specific game explains the idle
   * recorder (minimized, running but unlisted, not capturable). */
  detection?: DetectionStatus | null;
  /** Audio routing of the current or last replay session. */
  audio_routing?: AudioRoutingInfo | null;
}

export interface ApplicationAudioOptions {
  supported: boolean;
  executables: string[];
}

export type DetectionKind = 'minimized_waiting' | 'known_game_not_listed' | 'not_capturable';

/** Why detection is not capturing, naming the game involved. */
export interface DetectionStatus {
  kind: DetectionKind;
  exe: string | null;
  name: string | null;
  /** Short error (with HRESULT) for a failed capture start. */
  detail: string | null;
  /** Stable machine-readable reason code. */
  reason: string | null;
}

export interface CaptureApplication {
  exe: string;
  title: string;
  /** Summed working set of the executable's processes, in MB. */
  memory_mb: number;
  /** Window covers at least 90% of its monitor. */
  fullscreen: boolean;
  /** Shown by default in the picker: fullscreen, large window, or heavy. */
  big: boolean;
  /** The window is minimized (size/coverage use its restored rect). */
  minimized?: boolean;
  /** A known game's process runs but no window passed the picker
   * gates; shown as a recovery row, not a normal entry. */
  window_missing?: boolean;
  /** The executable's icon as a PNG data URL, when readable. */
  icon?: string | null;
}

export interface AudioDeviceInfo {
  name: string;
  kind: 'Output' | 'Input';
  is_default: boolean;
}

export interface ClipRecord {
  id: string;
  path: string;
  title: string;
  game: string;
  tag: string;
  description: string;
  favorite: boolean;
  duration_ms: number;
  width: number;
  height: number;
  fps: number;
  audio_tracks: number;
  size_bytes: number;
  created_at: number;
  thumb_path: string;
  seen: boolean;
  /** Persisted audio routing; null on clips saved before it existed. */
  audio_meta?: AudioClipMetadata | null;
}

export type SortOrder = 'Newest' | 'Oldest' | 'Longest' | 'FavoritesFirst';

export interface ClipQuery {
  search: string;
  game: string | null;
  favorites_only: boolean;
  sort: SortOrder | null;
}

export interface ToastMessage {
  id: number;
  kind: 'success' | 'error' | 'info';
  text: string;
}

export type PermissionKind = 'screen' | 'microphone' | 'input_monitoring';
export type PermissionState = 'granted' | 'denied' | 'not_determined' | 'restricted';

/** Privacy permissions held by the macOS recorder bundle (ClipaAe Recorder). */
export interface MacosPermissions {
  running: boolean;
  bundle_id?: string;
  app_name?: string;
  screen?: PermissionState;
  microphone?: PermissionState;
  input_monitoring?: PermissionState;
  /** False when the library spawned the recorder directly, so macOS may attribute requests to "ClipaAe". */
  independent?: boolean;
  /** Ad-hoc builds get a new identity on every rebuild, so macOS asks again. */
  adhoc_signature?: boolean;
  signed_by?: string;
}
