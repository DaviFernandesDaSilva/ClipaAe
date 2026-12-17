import { useRef, useState } from 'react';
import { Check, FolderOpen, Gamepad2, Plus, RefreshCw } from 'lucide-react';
import { listCaptureApplications, pickGameExecutable } from '../api';
import type { CaptureApplication } from '../types';
import { usePlatform } from '../platform';
import { useT } from '../i18n';

export function GamePicker({ games, onAdd }: { games: string[]; onAdd: (exe: string) => void }) {
  const t = useT();
  const platform = usePlatform();
  const windows = platform.os === 'windows';
  const [open, setOpen] = useState(false);
  const [applications, setApplications] = useState<CaptureApplication[]>([]);
  const [loading, setLoading] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [search, setSearch] = useState('');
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

  const add = (exe: string) => {
    if (hasGame(exe)) {
      setAddedMessage(t('gamepicker.alreadyAdded', { exe }));
      return;
    }
    onAdd(exe);
    setAddedMessage(t('gamepicker.added', { exe }));
  };

  const browse = async () => {
    if (browsing) return;
    setBrowsing(true);
    setError(null);
    try {
      const exe = await pickGameExecutable();
      if (exe) add(exe);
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
    add(exe);
    setManual('');
  };

  const filtered = applications.filter((app) => `${app.title} ${app.exe}`.toLowerCase().includes(search.trim().toLowerCase()));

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
          : !error && filtered.length === 0 ? <p className="capture-mode-help" role="status">
            {applications.length === 0 ? t('gamepicker.noWindows')
              : t('gamepicker.noMatches')}
          </p>
          : <ul className="running-games">
            {filtered.map((app) => {
              const added = hasGame(app.exe);
              return <li key={app.exe.toLowerCase()}>
                <div><strong>{app.title}</strong><span className="mono">{app.exe}</span></div>
                <button type="button" className="btn-secondary" disabled={added}
                  aria-label={added ? t('gamepicker.addedAria', { title: app.title }) : t('gamepicker.addAria', { title: app.title })} onClick={() => add(app.exe)}>
                  {added ? <Check size={14} /> : <Plus size={14} />} {added ? t('gamepicker.addedBtn') : t('gamepicker.addBtn')}
                </button>
              </li>;
            })}
          </ul>}
      </div>}
      {error && <p className="update-error" role="alert">{error}</p>}
      <p className="capture-mode-help game-picker-feedback" role="status">{addedMessage}</p>
      <details className="manual-game-entry">
        <summary>{t('gamepicker.manualSummary')}</summary>
        <div className="field-row">
          <input type="text" placeholder={windows ? 'Game.exe' : platform.os === 'macos' ? 'com.example.game' : 'game'} aria-label={t('gamepicker.manualAria')} value={manual}
            onChange={(event) => setManual(event.target.value)}
            onKeyDown={(event) => { if (event.key === 'Enter') { event.preventDefault(); addManually(); } }} />
          <button type="button" className="btn-secondary" onClick={addManually}><Plus size={14} /> {t('gamepicker.addGame')}</button>
        </div>
        {manualError && <p className="update-error" role="alert">{manualError}</p>}
      </details>
    </div>
  );
}
