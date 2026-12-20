import { usePlatform } from './platform';
import { useCallback, useEffect, useEffectEvent, useMemo, useRef, useState } from 'react';
import {
  buildMontage,
  copyClipToClipboard,
  deleteClip,
  exportVertical,
  getConfig,
  getDetectionDiagnostic,
  getRecorderStatus,
  ignoreAdminGameInRecorder,
  isLegacyPublishError,
  restartAsAdministrator,
  listCaptureApplications,
  pauseScreenRecording,
  revealInExplorer,
  saveConfig,
  setScreenRecording,
  startRecorder,
  stopRecorder,
  syncAndListClips,
  toggleFavorite,
  markClipSeen,
  triggerSaveClip,
  trimClip,
  updateClipDetails,
} from './api';
import { EditorView } from './components/EditorView';
import { LibraryView } from './components/LibraryView';
import { MontageModal } from './components/MontageModal';
import { SettingsModal } from './components/SettingsModal';
import { OnboardingModal } from './components/OnboardingModal';
import { WhatsNewModal } from './components/WhatsNewModal';
import { whatsNewDecision, type ChangelogEntry } from './changelogs';
import { prettyGameName } from './prettyGameName';
import { iconForGameLabel, matchCaptureApp, normalizeGameKey, type GameIconCandidate } from './gameIcons';
import { version as APP_VERSION } from '../package.json';
import { BellRing, Gamepad2, ShieldAlert, X } from 'lucide-react';
import { GamePicker } from './components/GamePicker';
import { Modal } from './components/Modal';
import { TopBar } from './components/TopBar';
import { useTheme } from './theme';
import { useLanguage, useT } from './i18n';
import { applyAccentColor } from './accent';
import { createRecordingTelemetry } from './recordingTelemetry';
import { useUpdater } from './updater';
import { UpdateDialog, UpdateNotice } from './components/Updates';
import type { CropRect } from './components/CropControls';
import type {
  CaptureMode,
  ClipRecord,
  Config,
  RecorderStatus,
  SortOrder,
  ToastMessage,
} from './types';

export function App() {
  const platform = usePlatform();
  const theme = useTheme();
  const { language, setLanguage } = useLanguage();
  const t = useT();
  const updater = useUpdater();
  const [status, setStatusSnapshot] = useState<RecorderStatus | null>(null);
  const [recordingTelemetry] = useState(createRecordingTelemetry);
  const statusKey = useRef('null');
  const setStatus = useCallback((latest: RecorderStatus | null) => {
    recordingTelemetry.update(latest?.screen_recording);
    let next = latest;
    if (latest?.screen_recording) {
      const { elapsed_ms, audio_peaks, ...screenRecording } = latest.screen_recording;
      next = { ...latest, screen_recording: screenRecording };
    }
    // Keep telemetry updates inside the recording monitor while the editor plays.
    const key = JSON.stringify(next);
    if (key === statusKey.current) return;
    statusKey.current = key;
    setStatusSnapshot(next);
  }, [recordingTelemetry]);
  const [config, setConfig] = useState<Config | null>(null);
  const [configError, setConfigError] = useState<string | null>(null);
  const loadConfig = useCallback(() => {
    getConfig()
      .then((cfg) => {
        setConfig(cfg);
        setConfigError(null);
      })
      .catch((e) => setConfigError(String(e)));
  }, []);
  // True after the recorder answered before and then stopped answering:
  // the header says "offline" instead of pretending the clipper is off.
  const [recorderOffline, setRecorderOffline] = useState(false);
  const hadStatusRef = useRef(false);
  const [clips, setClips] = useState<ClipRecord[]>([]);
  const [allGames, setAllGames] = useState<string[]>([]);
  const [loadingClips, setLoadingClips] = useState<boolean>(true);
  const [clipsError, setClipsError] = useState<string | null>(null);
  const [activeClipId, setActiveClipId] = useState<string | null>(null);

  const [search, setSearch] = useState<string>('');
  const [gameFilter, setGameFilter] = useState<string | null>(null);
  const [favoritesOnly, setFavoritesOnly] = useState<boolean>(false);
  const [sortOrder, setSortOrder] = useState<SortOrder>('Newest');

  const [settingsOpen, setSettingsOpen] = useState<boolean>(false);
  const [settingsTab, setSettingsTab] = useState<string | undefined>(undefined);
  const openSettings = useCallback((tab?: string) => {
    // Without a loaded config the modal cannot render; do not latch
    // the open state (it would pop up later, unprompted, when a
    // retry succeeds). The config-error banner explains and retries.
    if (!configRef.current) return;
    setSettingsTab(tab);
    setSettingsOpen(true);
  }, []);
  const [montageClips, setMontageClips] = useState<ClipRecord[] | null>(null);
  const [montageError, setMontageError] = useState<string | null>(null);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [exportProgress, setExportProgress] = useState<number | null>(null);
  const [toasts, setToasts] = useState<ToastMessage[]>([]);

  const toastSeq = useRef(1);
  const lastSavedClipRef = useRef<string | null | undefined>(undefined);
  const lastStatusErrorRef = useRef<string | null>(null);
  const lastScreenFileRef = useRef<string | null | undefined>(undefined);
  const lastScreenErrorRef = useRef<string | null>(null);
  const recordingCommandRevision = useRef(0);
  const configRef = useRef<Config | null>(config);
  configRef.current = config;
  const statusRef = useRef<RecorderStatus | null>(status);
  statusRef.current = status;
  const saveInFlightRef = useRef<Promise<void> | null>(null);
  const queuedConfigRef = useRef<{
    cfg: Config;
    waiters: { resolve: () => void; reject: (err: unknown) => void }[];
  } | null>(null);

  const toastShownAtRef = useRef<Map<string, number>>(new Map());
  const pushToast = useCallback((kind: ToastMessage['kind'], text: string) => {
    // Identical errors that toggle on/off in the status poll must not stack:
    // show each distinct error text at most once per 15 s window. Success and
    // info toasts (e.g. two clips saved back to back) always show.
    if (kind === 'error') {
      const now = Date.now();
      const last = toastShownAtRef.current.get(text) ?? 0;
      if (now - last < 15_000) return;
      toastShownAtRef.current.set(text, now);
      if (toastShownAtRef.current.size > 64) {
        for (const [key, at] of toastShownAtRef.current) {
          if (now - at >= 15_000) toastShownAtRef.current.delete(key);
        }
      }
    }
    const id = toastSeq.current++;
    setToasts((prev) => [...prev.slice(-3), { id, kind, text }]);
    // Errors often carry the only explanation of a failure; 3.2s is
    // not enough to read one, let alone act on it. They stay 10s
    // and can be dismissed by hand.
    window.setTimeout(() => {
      setToasts((prev) => prev.filter((t) => t.id !== id));
    }, kind === 'error' ? 10_000 : 3200);
  }, []);
  const dismissToast = useCallback((id: number) => {
    setToasts((prev) => prev.filter((t) => t.id !== id));
  }, []);

  const refreshClips = useCallback(async () => {
    try {
      const list = await syncAndListClips({
        search,
        game: gameFilter,
        favorites_only: favoritesOnly,
        sort: sortOrder,
      });
      setClipsError(null);
      setClips(list);
      // Keep navigation stable while a search or collection narrows the results.
      setAllGames(previous => {
        const games = list.map(clip => clip.game);
        return Array.from(new Set(search || gameFilter || favoritesOnly ? [...previous, ...games] : games)).sort((a, b) => a.localeCompare(b));
      });
    } catch (e) {
      // Keep the failure around: the toast expires in seconds, and
      // without this the library falls back to the "no clips yet"
      // pitch, which reads as if the clips were gone.
      setClipsError(String(e));
      pushToast('error', t('app.failedLoadingClips', { error: String(e) }));
    } finally {
      setLoadingClips(false);
    }
  }, [search, gameFilter, favoritesOnly, sortOrder, pushToast, t]);

  useEffect(loadConfig, [loadConfig]);

  useEffect(() => {
    if (config?.language && config.language !== language) setLanguage(config.language);
  }, [config?.language, language, setLanguage]);

  useEffect(() => {
    applyAccentColor(config?.accent_color);
  }, [config?.accent_color]);

  useEffect(() => {
    refreshClips();
  }, [refreshClips]);

  const refreshSavedClips = useEffectEvent(refreshClips);
  const [pageVisible, setPageVisible] = useState(() => !document.hidden);
  useEffect(() => {
    const updateVisibility = () => setPageVisible(!document.hidden);
    document.addEventListener('visibilitychange', updateVisibility);
    return () => document.removeEventListener('visibilitychange', updateVisibility);
  }, []);
  const recordingState = status?.screen_recording?.state ?? 'Idle';
  const recordingActive = recordingState !== 'Idle';
  const pollInterval = !pageVisible ? 1600
    : recordingState === 'Recording' || recordingState === 'Starting' ? 100
    : recordingState === 'Saving' ? 350 : 1600;
  useEffect(() => {
    if (!platform.recording) return;
    let active = true;
    let timer: number;
    let missedPolls = 0;
    const poll = async () => {
      const revision = recordingCommandRevision.current;
      try {
        const st = await getRecorderStatus().catch(() => null);
        if (!active || revision !== recordingCommandRevision.current) return;
        missedPolls = st ? 0 : missedPolls + 1;
        if (st) {
          hadStatusRef.current = true;
          setRecorderOffline(false);
        } else if (hadStatusRef.current && missedPolls >= 3) {
          setRecorderOffline(true);
        }
        if (recordingActive && !st && missedPolls < 3) return;
        setStatus(st);
        // Never surface the raw legacy publish error; the banner and this
        // toast carry the human explanation instead.
        const err = isLegacyPublishError(st?.error) ? t('publish.legacyError') : (st?.error ?? null);
        if (err && err !== lastStatusErrorRef.current) {
          pushToast('error', err);
        }
        lastStatusErrorRef.current = err;
        const rawScreenError = st?.screen_recording?.error ?? st?.screen_recording?.shortcut_error ?? null;
        const screenError = isLegacyPublishError(rawScreenError) ? t('publish.legacyError') : rawScreenError;
        if (screenError && screenError !== lastScreenErrorRef.current) {
          pushToast('error', screenError);
        }
        lastScreenErrorRef.current = screenError;
        if (st) {
          let saved = false;
          const prev = lastSavedClipRef.current;
          lastSavedClipRef.current = st.last_clip;
          if (st.last_clip && st.last_clip !== prev) {
            if (prev !== undefined) pushToast('success', t('app.newClipCaptured'));
            saved = true;
          }
          const previousScreenFile = lastScreenFileRef.current;
          const screenFile = st.screen_recording?.last_file ?? null;
          lastScreenFileRef.current = screenFile;
          if (screenFile && screenFile !== previousScreenFile) {
            if (previousScreenFile !== undefined) pushToast('success', t('app.recordingSaved'));
            saved = true;
          }
          if (saved) refreshSavedClips();
        }
      } finally {
        if (active) timer = window.setTimeout(poll, pollInterval);
      }
    };
    poll();
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [pushToast, setStatus, platform.recording, recordingActive, pollInterval, t]);

  const activeClip = useMemo(
    () => clips.find((c) => c.id === activeClipId) ?? null,
    [clips, activeClipId],
  );

  const handleStartRecorder = async () => {
    setBusyAction('start');
    try {
      await startRecorder();
      const st = await getRecorderStatus();
      setStatus(st);
      if (st?.error) {
        lastStatusErrorRef.current = st.error;
        pushToast('error', st.error);
      } else {
        lastStatusErrorRef.current = null;
        pushToast('success', t('app.clipperStarted'));
      }
    } catch (e) {
      pushToast('error', String(e));
    } finally {
      setBusyAction(null);
    }
  };

  const handleStopRecorder = async () => {
    setBusyAction('stop');
    try {
      await stopRecorder();
      setStatus(platform.os === 'windows' ? await getRecorderStatus() : null);
      pushToast('info', t('app.clipperStopped'));
    } catch (e) {
      pushToast('error', String(e));
    } finally {
      setBusyAction(null);
    }
  };

  const handleSaveClipNow = async () => {
    setBusyAction('save');
    try {
      await triggerSaveClip();
      pushToast('info', t('app.savingReplayClip'));
      window.setTimeout(refreshClips, 900);
    } catch (e) {
      pushToast('error', String(e));
    } finally {
      setBusyAction(null);
    }
  };

  const handleScreenRecording = async (enabled: boolean) => {
    recordingCommandRevision.current++;
    setBusyAction(enabled ? 'screen-start' : 'screen-stop');
    try {
      await setScreenRecording(enabled);
      const latest = await getRecorderStatus();
      recordingCommandRevision.current++;
      setStatus(latest);
    } catch (e) {
      pushToast('error', String(e));
    } finally {
      setBusyAction(null);
    }
  };

  const handlePauseRecording = async (paused: boolean) => {
    recordingCommandRevision.current++;
    setBusyAction('recording-pause');
    try {
      await pauseScreenRecording(paused);
      const latest = await getRecorderStatus();
      recordingCommandRevision.current++;
      setStatus(latest);
    } catch (error) {
      pushToast('error', String(error));
    } finally {
      setBusyAction(null);
    }
  };

  const handleChangeMode = async (mode: CaptureMode) => {
    setBusyAction('mode');
    try {
      const base = config ?? (await getConfig());
      const next: Config = { ...base, mode };
      await saveConfig(next);
      setConfig(next);
      setStatus(await getRecorderStatus());
      const modeLabel = mode === 'GameDetection'
        ? (platform.portal_capture ? t('app.modeSelectedWindow') : t('app.modeGames'))
        : mode === 'ScreenCapture' ? t('app.modeScreen') : t('app.modeActiveWindow');
      pushToast('success', t('app.captureMode', { mode: modeLabel }));
    } catch (e) {
      pushToast('error', String(e));
    } finally {
      setBusyAction(null);
    }
  };

  const performSaveConfig = useCallback(async (next: Config) => {
    if ((statusRef.current?.screen_recording?.state ?? 'Idle') !== 'Idle' && next.mode !== configRef.current?.mode) {
      throw new Error(t('app.stopRecordingFirst'));
    }
    await saveConfig(next);
    configRef.current = next;
    setConfig(next);
    if (platform.recording) {
      setStatus(await getRecorderStatus());
    }
    refreshClips();
  }, [platform.recording, refreshClips, setStatus, t]);

  const handleSaveConfig = useCallback((next: Config): Promise<void> => {
    return new Promise<void>((resolve, reject) => {
      queuedConfigRef.current = {
        cfg: next,
        waiters: [...(queuedConfigRef.current?.waiters ?? []), { resolve, reject }],
      };
      if (saveInFlightRef.current) return;
      saveInFlightRef.current = (async () => {
        while (queuedConfigRef.current) {
          const batch = queuedConfigRef.current;
          queuedConfigRef.current = null;
          try {
            await performSaveConfig(batch.cfg);
            batch.waiters.forEach((waiter) => waiter.resolve());
          } catch (error) {
            batch.waiters.forEach((waiter) => waiter.reject(error));
          }
        }
      })().finally(() => {
        saveInFlightRef.current = null;
      });
    });
  }, [performSaveConfig]);

  // "What's new" popup: once per version, after an update. Fresh
  // installs record the version silently (onboarding is the welcome).
  const [whatsNew, setWhatsNew] = useState<ChangelogEntry | null>(null);
  const whatsNewCheckedRef = useRef(false);
  useEffect(() => {
    if (!config || whatsNewCheckedRef.current) return;
    whatsNewCheckedRef.current = true;
    const decision = whatsNewDecision(APP_VERSION, config.last_seen_version ?? '', config.onboarding_done);
    if (decision.show && decision.entry) {
      setWhatsNew(decision.entry);
    } else if (decision.markSeen) {
      void handleSaveConfig({ ...config, last_seen_version: APP_VERSION }).catch(() => {});
    }
  }, [config, handleSaveConfig]);

  const closeWhatsNew = useCallback(() => {
    setWhatsNew(null);
    if (configRef.current) {
      void handleSaveConfig({ ...configRef.current, last_seen_version: APP_VERSION }).catch(() => {});
    }
  }, [handleSaveConfig]);

  // The recorder can change the config itself (undetected-game prompt,
  // tray actions). Refetch when its prompt resolves or the mode drifts,
  // so a later settings save does not overwrite those changes.
  const previousUndetectedRef = useRef<string | null>(null);
  useEffect(() => {
    const current = status?.undetected_game ?? null;
    const resolved = previousUndetectedRef.current !== null && current === null;
    previousUndetectedRef.current = current;
    const modeDrift = !!status && !!config && status.mode !== config.mode;
    if ((!resolved && !modeDrift) || settingsOpen) return;
    getConfig()
      .then((fresh) => {
        configRef.current = fresh;
        setConfig(fresh);
      })
      .catch(() => {});
  }, [status?.undetected_game, status?.mode, config?.mode, settingsOpen]);

  // Game-list changes from the banner and the header popup persist
  // through the config file (saveConfig also reloads the recorder),
  // not through recorder IPC: the config path works with any recorder
  // build and even while the recorder is down, and the supervisor
  // picks the new list up on its next poll.
  const persistGamesChange = async (mutate: (cfg: Config) => Config) => {
    const fresh = await getConfig();
    const next = mutate(fresh);
    await saveConfig(next);
    configRef.current = next;
    setConfig(next);
    const freshStatus = await getRecorderStatus().catch(() => null);
    if (freshStatus) setStatus(freshStatus);
  };

  const addGamePersisted = (exe: string, icon?: string | null) => persistGamesChange((cfg) => {
    const games = cfg.games.some((g) => g.toLowerCase() === exe.toLowerCase())
      ? cfg.games
      : [...cfg.games, exe];
    const key = exe.toLowerCase();
    const game_icons = icon && cfg.game_icons?.[key] !== icon
      ? { ...(cfg.game_icons ?? {}), [key]: icon }
      : cfg.game_icons;
    return { ...cfg, games, game_icons };
  });

  const ignoreGamePersisted = (exe: string) => persistGamesChange((cfg) => ({
    ...cfg,
    ignored_games: (cfg.ignored_games ?? []).some((g) => g.toLowerCase() === exe.toLowerCase())
      ? cfg.ignored_games
      : [...(cfg.ignored_games ?? []), exe],
  }));

  const [undetectedBusy, setUndetectedBusy] = useState(false);
  const handleUndetected = async (action: 'add' | 'ignore') => {
    const exe = status?.undetected_game;
    if (!exe || undetectedBusy) return;
    setUndetectedBusy(true);
    try {
      if (action === 'add') await addGamePersisted(exe);
      else await ignoreGamePersisted(exe);
      pushToast('success', t(action === 'add' ? 'undetected.added' : 'undetected.ignored', { game: prettyGameName(exe) }));
    } catch (e) {
      const detail = e instanceof Error ? e.message : String(e);
      pushToast('error', detail ? t('undetected.actionErrorDetail', { detail }) : t('undetected.actionError'));
    } finally {
      setUndetectedBusy(false);
    }
  };

  // Elevated-game + blocked-publish banners share the restart flow: the
  // UAC prompt can be cancelled, which is a calm info toast, not an error.
  const [adminBusy, setAdminBusy] = useState<'restart' | 'ignore' | null>(null);
  const handleRestartAsAdmin = async () => {
    if (adminBusy) return;
    setAdminBusy('restart');
    try {
      await restartAsAdministrator();
      // On success this process exits and the elevated instance takes over.
    } catch (e) {
      const detail = e instanceof Error ? e.message : String(e);
      if (detail.includes('admin_restart_cancelled')) {
        pushToast('info', t('admingame.cancelled'));
      } else {
        pushToast('error', t('admingame.restartError', { detail }));
      }
    } finally {
      setAdminBusy(null);
    }
  };

  const handleIgnoreAdminGame = async () => {
    const adminGame = status?.admin_game;
    if (!adminGame || adminBusy) return;
    setAdminBusy('ignore');
    try {
      const key = adminGame.ignore_key;
      await persistGamesChange((cfg) => ({
        ...cfg,
        ignored_admin_games: (cfg.ignored_admin_games ?? []).some((k) => k.toLowerCase() === key.toLowerCase())
          ? cfg.ignored_admin_games
          : [...(cfg.ignored_admin_games ?? []), key],
      }));
      // Clear the recorder's current warning right away, not on its next poll.
      await ignoreAdminGameInRecorder(key).catch(() => {});
      const freshStatus = await getRecorderStatus().catch(() => null);
      if (freshStatus) setStatus(freshStatus);
      pushToast('success', t('admingame.ignored', { name: adminGame.name }));
    } catch (e) {
      const detail = e instanceof Error ? e.message : String(e);
      pushToast('error', detail ? t('undetected.actionErrorDetail', { detail }) : t('undetected.actionError'));
    } finally {
      setAdminBusy(null);
    }
  };

  // Blocked clip publication: prefer the recorder's structured field;
  // fall back to translating the legacy raw error so old recorders
  // still get the human banner instead of "os error 5".
  const publishBlocked = status?.publish_blocked
    ?? (isLegacyPublishError(status?.error) ? { path: null, likely_admin: true } : null);
  const publishKey = publishBlocked
    ? `${publishBlocked.path ?? ''}|${status?.error ?? ''}|${publishBlocked.likely_admin ? 'admin' : ''}|${publishBlocked.disk_full ? 'disk' : ''}`
    : null;
  const [dismissedPublishKey, setDismissedPublishKey] = useState<string | null>(null);
  useEffect(() => {
    // A resolved block re-arms the banner for the next failure.
    if (!publishKey && dismissedPublishKey) setDismissedPublishKey(null);
  }, [publishKey, dismissedPublishKey]);
  const showPublishBanner = !!publishBlocked && publishKey !== dismissedPublishKey;

  const problemText = status?.config_problem ?? status?.storage_problem ?? null;
  const [dismissedProblem, setDismissedProblem] = useState<string | null>(null);
  useEffect(() => {
    if (!problemText && dismissedProblem) setDismissedProblem(null);
  }, [problemText, dismissedProblem]);
  const showProblemBanner = !!problemText && problemText !== dismissedProblem;

  // Header "Add game" popup: same picker as Settings, opened straight
  // from the no-game status so adding a game is one click from where
  // the problem is visible. Adds persist immediately; a failure throws
  // back into the picker, which keeps the modal open with the detail.
  const [gamePickerOpen, setGamePickerOpen] = useState(false);
  const [gamePickerBusy, setGamePickerBusy] = useState(false);
  const handleHeaderAddGame = async (exe: string, icon?: string | null) => {
    setGamePickerBusy(true);
    try {
      await addGamePersisted(exe, icon);
      pushToast('success', t('undetected.added', { game: prettyGameName(exe) }));
      setGamePickerOpen(false);
    } finally {
      setGamePickerBusy(false);
    }
  };

  // Header detection actions: adding a known game the recorder saw
  // running outside the list is always this explicit click (a removed
  // game is never re-added silently), and the not-capturable state
  // copies the same diagnostic Settings > Support offers.
  const [knownGameBusy, setKnownGameBusy] = useState(false);
  const handleAddKnownGame = async (exe: string) => {
    if (knownGameBusy) return;
    setKnownGameBusy(true);
    try {
      await addGamePersisted(exe);
      pushToast('success', t('undetected.added', { game: prettyGameName(exe) }));
    } catch (e) {
      const detail = e instanceof Error ? e.message : String(e);
      pushToast('error', detail ? t('undetected.actionErrorDetail', { detail }) : t('undetected.actionError'));
    } finally {
      setKnownGameBusy(false);
    }
  };

  const [diagnosticBusy, setDiagnosticBusy] = useState(false);
  const handleCopyDiagnostic = async () => {
    if (diagnosticBusy) return;
    setDiagnosticBusy(true);
    try {
      const text = await getDetectionDiagnostic();
      try {
        await navigator.clipboard.writeText(text);
        pushToast('success', t('settings.diagnostics.detectionCopied'));
      } catch {
        // No clipboard access: land on Support, where the same
        // button shows the report for manual copying.
        pushToast('info', t('settings.diagnostics.detectionManual'));
        openSettings('support');
      }
    } catch (e) {
      pushToast('error', t('settings.diagnostics.detectionCopyFailed', { error: String(e) }));
    } finally {
      setDiagnosticBusy(false);
    }
  };

  // Icon backfill: the cache only fills when a game is added through
  // the picker, so games that reach the library any other way — the
  // recorder prompt, the tray, a screen recording of an unlisted
  // game — sit in the sidebar with the generic gamepad. Resolve
  // those from the picker's capture-applications scan: the buffered
  // target, the undetected game, the screen-recording target, and
  // every game the library sidebar shows. Attempts retry on a 30 s
  // per-game cooldown, re-triggered by target/library changes, the
  // picker opening, and the cooldown tick itself, so a game opened
  // later still gets its icon without scanning in a loop. Once
  // cached, the icon lives in the config and survives the game (and
  // the app) closing.
  const iconAttemptRef = useRef<Map<string, number>>(new Map());
  const iconScanInFlightRef = useRef(false);
  const [iconCooldownTick, setIconCooldownTick] = useState(0);
  useEffect(() => {
    const timer = window.setInterval(() => setIconCooldownTick((tick) => tick + 1), 30_000);
    return () => window.clearInterval(timer);
  }, []);

  const iconCandidates = useMemo<GameIconCandidate[]>(() => {
    const byKey = new Map<string, GameIconCandidate>();
    const add = (label: string | null | undefined, exe?: string) => {
      if (!label) return;
      const key = normalizeGameKey(exe ?? label);
      const existing = byKey.get(key);
      if (existing) {
        if (exe && !existing.exe) existing.exe = exe;
        return;
      }
      byKey.set(key, { key, label, exe });
    };
    if (status?.target) add(prettyGameName(status.target), status.target);
    if (status?.undetected_game) add(prettyGameName(status.undetected_game), status.undetected_game);
    add(status?.screen_recording?.target);
    for (const game of allGames) add(game, /\.exe$/i.test(game) ? game : undefined);
    return [...byKey.values()];
  }, [status?.target, status?.undetected_game, status?.screen_recording?.target, allGames]);

  useEffect(() => {
    const cfg = configRef.current;
    if (!cfg || !platform.recording || iconScanInFlightRef.current) return;
    const now = Date.now();
    const due = iconCandidates.filter((candidate) => {
      if (iconForGameLabel(cfg.game_icons, candidate.exe ?? candidate.label)) return false;
      return now - (iconAttemptRef.current.get(candidate.key) ?? 0) >= 30_000;
    });
    if (due.length === 0) return;
    for (const candidate of due) iconAttemptRef.current.set(candidate.key, now);
    iconScanInFlightRef.current = true;
    void (async () => {
      try {
        const apps = await listCaptureApplications();
        const found = new Map<string, string>();
        for (const candidate of due) {
          const app = matchCaptureApp(apps, candidate);
          if (!app) continue;
          if (app.icon) found.set(app.exe.toLowerCase(), app.icon);
          else console.warn(`ClipaAe: no icon could be extracted for ${app.exe} (${candidate.label})`);
        }
        if (found.size === 0) return;
        // Merge over the freshest config so a concurrent settings or
        // recorder save is never overwritten by this backfill.
        const fresh = await getConfig();
        const merged = { ...(fresh.game_icons ?? {}) };
        let changed = false;
        for (const [exe, icon] of found) {
          if (merged[exe] !== icon) {
            merged[exe] = icon;
            changed = true;
          }
        }
        if (!changed) return;
        const next = { ...fresh, game_icons: merged };
        await saveConfig(next);
        configRef.current = next;
        setConfig(next);
      } catch (e) {
        console.warn('ClipaAe: game icon backfill failed', e);
      } finally {
        iconScanInFlightRef.current = false;
      }
    })();
  }, [iconCandidates, config?.game_icons, gamePickerOpen, settingsOpen, iconCooldownTick, platform.recording]);

  // New-clip badges: a clip stays "new" until the user interacts with
  // it, 20 minutes pass with the library open, or the app closes
  // (closing marks everything seen on the Rust side).
  const NEW_BADGE_MS = 20 * 60 * 1000;
  const badgeShownAtRef = useRef<Map<string, number>>(new Map());
  const markSeen = useCallback((clip: ClipRecord) => {
    if (clip.seen) return;
    badgeShownAtRef.current.delete(clip.id);
    setClips((prev) => prev.map((c) => (c.id === clip.id ? { ...c, seen: true } : c)));
    void markClipSeen(clip.id).catch(() => {});
  }, []);
  useEffect(() => {
    const now = Date.now();
    for (const clip of clips) {
      if (!clip.seen && !badgeShownAtRef.current.has(clip.id)) {
        badgeShownAtRef.current.set(clip.id, now);
      }
    }
    const timer = window.setInterval(() => {
      const cutoff = Date.now() - NEW_BADGE_MS;
      const expired = [...badgeShownAtRef.current.entries()]
        .filter(([, shownAt]) => shownAt <= cutoff)
        .map(([id]) => id);
      if (expired.length === 0) return;
      for (const id of expired) badgeShownAtRef.current.delete(id);
      setClips((prev) => prev.map((c) => (expired.includes(c.id) ? { ...c, seen: true } : c)));
      for (const id of expired) void markClipSeen(id).catch(() => {});
    }, 30_000);
    return () => window.clearInterval(timer);
  }, [clips]);

  const handleToggleFavorite = async (clip: ClipRecord) => {
    const next = !clip.favorite;
    setClips((prev) => prev.map((c) => (c.id === clip.id ? { ...c, favorite: next } : c)));
    try {
      await toggleFavorite(clip.id, next);
    } catch (e) {
      pushToast('error', String(e));
      refreshClips();
    }
  };

  const handleCopyClip = async (
    id: string,
    startSecs?: number,
    endSecs?: number,
    mutedTracks?: boolean[],
    trackVolumes?: number[],
  ): Promise<boolean> => {
    if (busyAction) return false;
    setBusyAction('share');
    setExportProgress(0);
    try {
      const size = await copyClipToClipboard(id, startSecs, endSecs, mutedTracks, trackVolumes, setExportProgress);
      pushToast('success', size > 0
        ? t('app.clipCopiedSized', { size: (size / 1_000_000).toFixed(1) })
        : t('app.clipCopied'));
      return true;
    } catch (e) {
      pushToast('error', String(e));
      return false;
    } finally {
      setBusyAction(null);
      setExportProgress(null);
    }
  };

  const handleReveal = async (path: string) => {
    try {
      await revealInExplorer(path);
    } catch (e) {
      pushToast('error', String(e));
    }
  };

  const handleDeleteClip = async (clip: ClipRecord) => {
    try {
      await deleteClip(clip.id);
      if (activeClipId === clip.id) setActiveClipId(null);
      setClips((prev) => prev.filter((c) => c.id !== clip.id));
      pushToast('info', t('app.deletedClip', { title: clip.title }));
    } catch (e) {
      pushToast('error', String(e));
    }
  };

  const handleDeleteClips = async (targets: ClipRecord[]) => {
    const failedIds = new Set<string>();
    for (const clip of targets) {
      try {
        await deleteClip(clip.id);
      } catch {
        failedIds.add(clip.id);
      }
    }
    const deletedIds = new Set(
      targets.filter((c) => !failedIds.has(c.id)).map((c) => c.id),
    );
    if (activeClipId && deletedIds.has(activeClipId)) setActiveClipId(null);
    setClips((prev) => prev.filter((c) => !deletedIds.has(c.id)));
    if (deletedIds.size)
      pushToast(
        'info',
        t(deletedIds.size === 1 ? 'app.deletedClipsOne' : 'app.deletedClipsMany', {
          count: deletedIds.size,
        }),
      );
    if (failedIds.size)
      pushToast(
        'error',
        t(failedIds.size === 1 ? 'app.deleteClipsFailedOne' : 'app.deleteClipsFailedMany', {
          count: failedIds.size,
        }),
      );
  };

  const handleSaveDetails = async (
    id: string,
    title: string,
    tag: string,
    description: string,
  ) => {
    try {
      await updateClipDetails(id, title, tag, description);
      setClips((prev) =>
        prev.map((c) => (c.id === id ? { ...c, title, tag, description } : c)),
      );
    } catch (e) {
      pushToast('error', String(e));
      // Rethrow so the editor does not flash its "saved" check for a
      // write that never landed.
      throw e;
    }
  };

  const handleTrimClip = async (
    id: string,
    startSecs: number,
    endSecs: number,
    mutedTracks: boolean[],
    trackVolumes: number[],
  ) => {
    setBusyAction('trim');
    setExportProgress(0);
    try {
      const created = await trimClip(id, startSecs, endSecs, mutedTracks, trackVolumes, setExportProgress);
      await refreshClips();
      setActiveClipId(created.id);
      pushToast('success', t('app.savedTrim', { title: created.title }));
    } catch (e) {
      pushToast('error', String(e));
    } finally {
      setBusyAction(null);
      setExportProgress(null);
    }
  };

  const handleExportVertical = async (
    id: string,
    blurBg: boolean,
    startSecs: number | null,
    endSecs: number | null,
    mutedTracks: boolean[],
    trackVolumes: number[],
    crop?: CropRect,
  ) => {
    setBusyAction('export916');
    setExportProgress(0);
    try {
      const created = await exportVertical(
        id,
        blurBg,
        startSecs,
        endSecs,
        mutedTracks,
        trackVolumes,
        crop,
        setExportProgress,
      );
      await refreshClips();
      setActiveClipId(created.id);
      pushToast('success', t(crop ? 'app.exportedCroppedClip' : 'app.exportedVerticalClip', { title: created.title }));
    } catch (e) {
      pushToast('error', String(e));
    } finally {
      setBusyAction(null);
      setExportProgress(null);
    }
  };

  const handleBuildMontage = async (ids: string[], title: string) => {
    setBusyAction('montage');
    setExportProgress(0);
    setMontageError(null);
    try {
      const created = await buildMontage(ids, title, setExportProgress);
      setMontageClips(null);
      await refreshClips();
      setActiveClipId(created.id);
      pushToast('success', t('app.montageReady', { title: created.title }));
    } catch (e) {
      // The modal stays open on failure and a toast would render
      // behind its backdrop, so the error lives in the modal.
      setMontageError(String(e));
    } finally {
      setBusyAction(null);
      setExportProgress(null);
    }
  };

  return (
    <div className="app-shell" onDragStart={(event) => event.preventDefault()}>
      <TopBar
        status={status}
        recorderOffline={recorderOffline}
        recordingTelemetry={recordingTelemetry}
        config={config}
        busyAction={busyAction}
        onStartRecorder={handleStartRecorder}
        onStopRecorder={handleStopRecorder}
        onSaveClipNow={handleSaveClipNow}
        onScreenRecording={handleScreenRecording}
        onPauseRecording={handlePauseRecording}
        onChangeMode={handleChangeMode}
        onOpenFolder={() => config?.clips_dir && handleReveal(config.clips_dir)}
        onRefreshClips={refreshClips}
        onOpenSettings={() => openSettings()}
        onAddGame={() => setGamePickerOpen(true)}
        onAddKnownGame={(exe) => void handleAddKnownGame(exe)}
        knownGameBusy={knownGameBusy}
        onCopyDiagnostic={() => void handleCopyDiagnostic()}
        diagnosticBusy={diagnosticBusy}
      />

      <UpdateNotice updater={updater} />

      {configError && !config && (
        <div className="undetected-banner problem-banner config-error-banner" role="alert">
          <ShieldAlert size={16} aria-hidden="true" />
          <div className="banner-copy">
            <strong>{t('app.configLoadFailedTitle')}</strong>
            <p>{t('app.configLoadFailedBody', { error: configError })}</p>
          </div>
          <div className="undetected-banner-actions">
            <button type="button" className="btn-primary" onClick={loadConfig}>
              {t('common.retry')}
            </button>
          </div>
        </div>
      )}

      {status?.undetected_game && (
        <div className="undetected-banner" role="status">
          <BellRing size={16} aria-hidden="true" />
          <p>{t('undetected.banner', { game: prettyGameName(status.undetected_game) })}</p>
          <div className="undetected-banner-actions">
            <button type="button" className="btn-primary" disabled={undetectedBusy}
              onClick={() => void handleUndetected('add')}>
              {t('undetected.add')}
            </button>
            <button type="button" className="btn-ghost" disabled={undetectedBusy}
              onClick={() => void handleUndetected('ignore')}>
              {t('undetected.ignore')}
            </button>
          </div>
        </div>
      )}

      {status?.admin_game && (
        <div className="undetected-banner admin-game-banner" role="status">
          <ShieldAlert size={16} aria-hidden="true" />
          <div className="banner-copy">
            <strong>{t('admingame.title')}</strong>
            <p>{t(status.admin_game.likely ? 'admingame.bodyLikely' : 'admingame.bodyConfirmed', { name: status.admin_game.name })}</p>
          </div>
          <div className="undetected-banner-actions">
            <button type="button" className="btn-primary" disabled={adminBusy !== null}
              onClick={() => void handleRestartAsAdmin()}>
              {adminBusy === 'restart' ? t('admingame.restarting') : t('admingame.restart')}
            </button>
            <button type="button" className="btn-ghost" disabled={adminBusy !== null}
              onClick={() => void handleIgnoreAdminGame()}>
              {t('admingame.ignore')}
            </button>
          </div>
        </div>
      )}

      {showPublishBanner && publishBlocked && (
        <div className="undetected-banner publish-banner" role="status">
          <ShieldAlert size={16} aria-hidden="true" />
          <div className="banner-copy">
            <strong>{t('publish.title')}</strong>
            <p>{t(publishBlocked.disk_full ? 'publish.diskFullBody' : 'publish.body')}</p>
            {publishBlocked.path && (
              <p>{t('publish.savedAt', { path: publishBlocked.path })}</p>
            )}
          </div>
          <div className="undetected-banner-actions">
            {/* Restarting as administrator only helps a permission
                block; for a full disk it is a dead end. */}
            {publishBlocked.likely_admin && (
              <button type="button" className="btn-primary" disabled={adminBusy !== null}
                onClick={() => void handleRestartAsAdmin()}>
                {adminBusy === 'restart' ? t('admingame.restarting') : t('admingame.restart')}
              </button>
            )}
            <button type="button" className={publishBlocked.likely_admin ? 'btn-secondary' : 'btn-primary'} disabled={adminBusy !== null}
              onClick={() => openSettings('library')}>
              {t('publish.openSettings')}
            </button>
            <button type="button" className="btn-icon" disabled={adminBusy !== null}
              onClick={() => setDismissedPublishKey(publishKey)}
              aria-label={t('publish.dismiss')} title={t('publish.dismiss')}>
              <X size={14} />
            </button>
          </div>
        </div>
      )}

      {showProblemBanner && problemText && (
        <div className="undetected-banner problem-banner" role="status">
          <BellRing size={16} aria-hidden="true" />
          <div className="banner-copy">
            <strong>{t('problem.title')}</strong>
            <p>{problemText}</p>
          </div>
          <div className="undetected-banner-actions">
            <button type="button" className="btn-secondary"
              onClick={() => openSettings('library')}>
              {t('publish.openSettings')}
            </button>
            <button type="button" className="btn-icon"
              onClick={() => setDismissedProblem(problemText)}
              aria-label={t('publish.dismiss')} title={t('publish.dismiss')}>
              <X size={14} />
            </button>
          </div>
        </div>
      )}

      {activeClip ? (
        <EditorView
          theme={theme.resolved}
          clip={activeClip}
          busyAction={busyAction}
          exportProgress={exportProgress}
          onBack={() => setActiveClipId(null)}
          onSaveDetails={handleSaveDetails}
          onTrimClip={handleTrimClip}
          onExportVertical={handleExportVertical}
          onCopyClip={handleCopyClip}
          onRevealClip={handleReveal}
          onDeleteClip={handleDeleteClip}
        />
      ) : (
        <LibraryView
          clips={clips}
          allGames={allGames}
          gameIcons={config?.game_icons}
          loading={loadingClips}
          loadError={clipsError}
          onRetryLoad={refreshClips}
          search={search}
          gameFilter={gameFilter}
          favoritesOnly={favoritesOnly}
          sortOrder={sortOrder}
          hotkey={status?.hotkey ?? config?.hotkey ?? 'Alt+S'}
          clipsDir={config?.clips_dir ?? ''}
          onSearchChange={setSearch}
          onGameFilterChange={setGameFilter}
          onFavoritesOnlyChange={setFavoritesOnly}
          onSortOrderChange={setSortOrder}
          onOpenClip={(c) => { markSeen(c); setActiveClipId(c.id); }}
          onClipSeen={markSeen}
          onToggleFavorite={handleToggleFavorite}
          onCopyClip={(c) => handleCopyClip(c.id)}
          onRevealClip={(c) => handleReveal(c.path)}
          onDeleteClip={handleDeleteClip}
          onDeleteClips={handleDeleteClips}
          onCreateMontage={(picked) => { setMontageError(null); setMontageClips(picked); }}
        />
      )}

      {config && !config.onboarding_done && (
        <OnboardingModal
          config={config}
          onFinish={async (next) => {
            await handleSaveConfig({ ...next, onboarding_done: true, last_seen_version: APP_VERSION });
            if (next.start_clipper_on_launch && platform.recording) {
              await startRecorder().catch(() => {});
            }
          }}
        />
      )}

      {whatsNew && config?.onboarding_done && (
        <WhatsNewModal version={APP_VERSION} entry={whatsNew} onClose={closeWhatsNew} />
      )}

      {settingsOpen && config && (
        <SettingsModal
          initialTab={settingsTab}
          updater={updater}
          themePreference={theme.preference}
          onThemeChange={theme.changePreference}
          config={config}
          audioWarnings={status?.audio_warnings}
          onClose={() => setSettingsOpen(false)}
          onSave={handleSaveConfig}
        />
      )}

      {gamePickerOpen && config && (
        <Modal titleId="add-game-title" busy={gamePickerBusy} onClose={() => setGamePickerOpen(false)}>
          <div className="modal-header">
            <div className="modal-title-group">
              <Gamepad2 size={20} color="var(--primary)" />
              <div>
                <h2 id="add-game-title">{t('topbar.addGameTitle')}</h2>
                <p className="modal-subtitle">{t('topbar.addGameSubtitle')}</p>
              </div>
            </div>
            <button type="button" className="btn-icon" onClick={() => setGamePickerOpen(false)}
              aria-label={t('common.close')} title={t('common.close')}>
              <X size={16} />
            </button>
          </div>
          <div className="modal-body">
            <GamePicker games={config.games} autoOpen immediate onAdd={handleHeaderAddGame} />
          </div>
        </Modal>
      )}

      {montageClips && (
        <MontageModal
          initialClips={montageClips}
          busy={busyAction === 'montage'}
          progress={exportProgress}
          error={montageError}
          onClose={() => { setMontageClips(null); setMontageError(null); }}
          onBuild={handleBuildMontage}
        />
      )}

      <div className="toast-stack" aria-live="polite">
        {toasts.map((toast) => (
          <div key={toast.id} className={`toast ${toast.kind}`}>
            <span>{toast.text}</span>
            {toast.kind === 'error' && (
              <button
                type="button"
                className="toast-dismiss"
                aria-label={t('common.close')}
                title={t('common.close')}
                onClick={() => dismissToast(toast.id)}
              >
                <X size={13} />
              </button>
            )}
          </div>
        ))}
      </div>
      <UpdateDialog updater={updater} />
    </div>
  );
}
export default App;
