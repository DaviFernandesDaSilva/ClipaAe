import { useEffect, useRef, useState } from 'react';
import { Check, ChevronDown, ChevronUp, FolderOpen, Gamepad2, Plus, RefreshCw } from 'lucide-react';
import { listCaptureApplications, pickGameExecutable } from '../api';
import type { CaptureApplication } from '../types';
import { usePlatform } from '../platform';
import { useT } from '../i18n';
import { knownGameName, prettyGameName } from '../prettyGameName';

export function GamePicker({ games, onAdd, autoOpen = false, immediate = false }: {
  games: string[];
  onAdd: (exe: string, icon?: string | null) => Promise<void> | void;
  autoOpen?: boolean;
  // Immediate adds persist right away (header popup) instead of editing
  // a settings draft: feedback waits for the async add to finish, a
  // failure stays inline here, and the "save settings" draft message
  // never appears.
  immediate?: boolean;
}) {
  const t = useT();
  const platform = usePlatform();
  const windows = platform.os === 'windows';
  const [open, setOpen] = useState(autoOpen);
  const [applications, setApplications] = useState<CaptureApplication[]>([]);
  const [loading, setLoading] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const [adding, setAdding] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [search, setSearch] = useState('');
  const [showAll, setShowAll] = useState(false);
  const [manual, setManual] = useState('');
  const [manualError, setManualError] = useState<string | null>(null);
  const [addedMessage, setAddedMessage] = useState<string | null>(null);
  const refreshing = useRef(false);
  const hasGame = (exe: string) => games.some((game) => game.toLowerCase() === exe.toLowerCase());

  const refresh = async () => {
    if (refreshing.current) return;
    refreshing.current = true;
    setLoading(true);
    setError(null);
    try {
      setApplications(await listCaptureApplications());
    } catch {
      setError(t('gamepicker.loadError'));
    } finally {
      refreshing.current = false;
      setLoading(false);
    }
  };

  // Opened from the header's "Add game" button: start expanded and scan
  // right away, so the popup lands on the list, not on a toggle.
  useEffect(() => {
    if (autoOpen) void refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [autoOpen]);

  const add = async (exe: string, icon?: string | null) => {
    if (hasGame(exe)) {
      setAddedMessage(t('gamepicker.alreadyAdded', { exe }));
      return;
    }
    if (!immediate) {
      onAdd(exe, icon);
      setAddedMessage(t('gamepicker.added', { exe }));
      return;
    }
    if (adding) return;
    setAdding(exe);
    setError(null);
    setAddedMessage(null);
    try {
      await onAdd(exe, icon);
    } catch (e) {
      const detail = e instanceof Error ? e.message : String(e);
      setError(t('gamepicker.addFailed', { exe, detail }));
    } finally {
      setAdding(null);
    }
  };

  const browse = async () => {
    if (browsing) return;
    setBrowsing(true);
    setError(null);
    try {
      const exe = await pickGameExecutable();
      if (exe) await add(exe);
    } catch {
      setError(t('gamepicker.selectError'));
    } finally {
      setBrowsing(false);
    }
  };

  const addManually = () => {
    const name = manual.trim();
    const exe = windows && !name.toLowerCase().endsWith('.exe') ? `${name}.exe` : name;
    if (!name || (windows && exe.length <= 4) || /[\\/\x00-\x1f]/.test(exe) || (windows && /[:*?"<>|]/.test(exe))) {
      setManualError(windows ? t('gamepicker.manualErrorWindows') : t('gamepicker.manualErrorOther'));
      return;
    }
    setManualError(null);
    void add(exe);
    setManual('');
  };

  const query = search.trim().toLowerCase();
  // Searching looks at every application; browsing shows only the big
  // ones (fullscreen, large window, or heavy) until "show all" is on.
  const visible = applications.filter((app) => {
    if (query) {
      return `${app.title} ${app.exe} ${prettyGameName(app.exe)}`.toLowerCase().includes(query);
    }
    return showAll || app.big;
  });
  const hiddenCount = applications.filter((app) => !app.big).length;

  return (
    <div className="game-picker">
      <p className="capture-mode-help">{windows ? t('gamepicker.helpWindows') : t('gamepicker.helpOther')}</p>
      <div className="game-picker-actions">
        <button type="button" className="btn-secondary" aria-expanded={open} aria-controls="running-game-picker"
          onClick={() => { setOpen(!open); if (!open) void refresh(); }}>
          <Gamepad2 size={14} /> {open ? t('gamepicker.hideApps') : t('gamepicker.chooseApp')}
        </button>
        <button type="button" className="btn-secondary" disabled={browsing} onClick={() => void browse()}>
          <FolderOpen size={14} /> {browsing ? t('gamepicker.choosing') : windows ? t('gamepicker.browseExe') : t('gamepicker.browseApp')}
        </button>
      </div>
      {open && <div id="running-game-picker" className="running-game-picker" aria-label={t('gamepicker.runningApps')}>
        <div className="field-row">
          <input type="search" aria-label={t('gamepicker.searchApps')} placeholder={t('gamepicker.searchPlaceholder')}
            value={search} onChange={(event) => setSearch(event.target.value)} />
          <button type="button" className="btn-secondary" disabled={loading} onClick={() => void refresh()}>
            <RefreshCw size={14} /> {t('common.refresh')}
          </button>
        </div>
        {loading ? <p className="capture-mode-help" role="status">{t('gamepicker.loadingApps')}</p>
          : !error && visible.length === 0 ? <p className="capture-mode-help" role="status">
            {applications.length === 0 ? t('gamepicker.noWindows')
              : t('gamepicker.noMatches')}
          </p>
          : <ul className="running-games">
            {visible.map((app) => {
              const added = hasGame(app.exe);
              const displayName = knownGameName(app.exe) ?? app.title;
              return <li key={app.exe.toLowerCase()}>
                <span className="running-game-icon" aria-hidden="true">
                  {app.icon
                    ? <img src={app.icon} alt="" width={28} height={28} />
                    : <Gamepad2 size={20} />}
                </span>
                <div className="running-game-info">
                  <strong>{displayName}</strong>
                  <span className="running-game-meta">
                    <span className="mono">{app.exe}</span>
                    {app.fullscreen && <span className="app-badge">{t('gamepicker.fullscreen')}</span>}
                  </span>
                </div>
                <button type="button" className="btn-secondary" disabled={added || adding !== null}
                  aria-label={added ? t('gamepicker.addedAria', { title: app.title }) : t('gamepicker.addAria', { title: app.title })} onClick={() => void add(app.exe, app.icon)}>
                  {added ? <Check size={14} /> : <Plus size={14} />} {added ? t('gamepicker.addedBtn') : t('gamepicker.addBtn')}
                </button>
              </li>;
            })}
          </ul>}
        {!loading && !query && hiddenCount > 0 && (
          <button type="button" className="btn-secondary game-picker-show-all" aria-expanded={showAll}
            onClick={() => setShowAll(!showAll)}>
            {showAll ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
            {showAll ? t('gamepicker.showBigOnly') : t('gamepicker.showAll')}
          </button>
        )}
      </div>}
      {error && <p className="update-error" role="alert">{error}</p>}
      <p className="capture-mode-help game-picker-feedback" role="status">{addedMessage}</p>
      <details className="manual-game-entry">
        <summary>{t('gamepicker.manualSummary')}</summary>
        <div className="field-row">
          <input type="text" placeholder={windows ? 'Game.exe' : platform.os === 'macos' ? 'com.example.game' : 'game'} aria-label={t('gamepicker.manualAria')} value={manual}
            onChange={(event) => setManual(event.target.value)}
            onKeyDown={(event) => { if (event.key === 'Enter') { event.preventDefault(); addManually(); } }} />
          <button type="button" className="btn-secondary" disabled={adding !== null} onClick={addManually}><Plus size={14} /> {t('gamepicker.addGame')}</button>
        </div>
        {manualError && <p className="update-error" role="alert">{manualError}</p>}
      </details>
    </div>
  );
}
