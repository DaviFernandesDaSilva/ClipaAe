import { useState } from 'react';
import { Check, FolderOpen, MessagesSquare, RefreshCw } from 'lucide-react';
import { pickGameExecutable } from '../api';
import { useT } from '../i18n';
import { chatDisplayName, type ChatCandidate } from '../chatApps';

interface ChatAppPickerProps {
  idPrefix: string;
  /** Currently chosen chat executable (the config value), or null. */
  selected: string | null;
  candidates: ChatCandidate[];
  loading: boolean;
  loadError: boolean;
  chatInvalid: boolean;
  windows: boolean;
  /** Every running executable, for the manual-entry suggestions. */
  datalistExecutables: string[];
  onSelect: (exe: string) => void;
  onManualChange: (value: string | null) => void;
  onManualBlur: (trimmed: string | null) => void;
  onRefresh: () => void;
}

/**
 * Voice-chat application picker: only known chat/voice apps that are
 * currently open, with their real icons. Browsers, editors and games
 * never appear here; manual entry stays tucked away as an advanced
 * option for anything outside the allowlist.
 */
export function ChatAppPicker({
  idPrefix,
  selected,
  candidates,
  loading,
  loadError,
  chatInvalid,
  windows,
  datalistExecutables,
  onSelect,
  onManualChange,
  onManualBlur,
  onRefresh,
}: ChatAppPickerProps) {
  const t = useT();
  const [search, setSearch] = useState('');
  const [browsing, setBrowsing] = useState(false);
  const [browseError, setBrowseError] = useState<string | null>(null);

  const browse = async () => {
    if (browsing) return;
    setBrowsing(true);
    setBrowseError(null);
    try {
      const exe = await pickGameExecutable();
      if (exe) onSelect(exe);
    } catch {
      setBrowseError(t('chatpicker.browseError'));
    } finally {
      setBrowsing(false);
    }
  };

  const query = search.trim().toLowerCase();
  // Candidates are already only open chat/voice apps; search narrows them.
  const visible = candidates.filter((app) =>
    !query || `${app.name} ${app.exe} ${chatDisplayName(app.exe)}`.toLowerCase().includes(query));
  const isChosen = (exe: string) => selected !== null && selected.toLowerCase() === exe.toLowerCase();

  return (
    <div className="chat-picker" aria-label={t('gamepicker.runningApps')}>
      <div className="field-row">
        <input type="search" aria-label={t('gamepicker.searchApps')} placeholder={t('chatpicker.searchPlaceholder')}
          value={search} onChange={(event) => setSearch(event.target.value)} />
        <button type="button" className="btn-secondary" disabled={loading} onClick={onRefresh}>
          <RefreshCw size={14} /> {t('common.refresh')}
        </button>
      </div>
      {loading ? <p className="capture-mode-help" role="status">{t('gamepicker.loadingApps')}</p>
        : loadError ? <p className="update-error" role="alert">{t('chatpicker.loadError')}</p>
        : visible.length === 0 ? <p className="capture-mode-help" role="status">
          {candidates.length === 0 ? t('chatpicker.noChatAppsOpen') : t('chatpicker.noMatches')}
        </p>
        : <ul className="running-games">
          {visible.map((app) => {
            const chosen = isChosen(app.exe);
            return <li key={app.exe.toLowerCase()}>
              <span className="running-game-icon" aria-hidden="true">
                {app.icon
                  ? <img src={app.icon} alt="" width={28} height={28} />
                  : <MessagesSquare size={20} />}
              </span>
              <div className="running-game-info">
                <strong>{app.name}</strong>
                <span className="running-game-meta">
                  <span className="mono">{app.exe}</span>
                </span>
              </div>
              <button type="button" className="btn-secondary" disabled={chosen}
                aria-label={chosen ? t('chatpicker.chosenAria', { name: app.name }) : t('chatpicker.useAria', { name: app.name })}
                onClick={() => onSelect(app.exe)}>
                {chosen ? <Check size={14} /> : null} {chosen ? t('chatpicker.chosen') : t('chatpicker.use')}
              </button>
            </li>;
          })}
        </ul>}
      <div className="game-picker-actions">
        <button type="button" className="btn-secondary" disabled={browsing} onClick={() => void browse()}>
          <FolderOpen size={14} /> {browsing ? t('gamepicker.choosing') : windows ? t('chatpicker.browseExe') : t('gamepicker.browseApp')}
        </button>
      </div>
      {browseError && <p className="update-error" role="alert">{browseError}</p>}
      <details className="manual-game-entry">
        <summary>{t('gamepicker.manualSummary')}</summary>
        <div className="field-group" style={{ marginTop: 10 }}>
          <label htmlFor={`${idPrefix}-chat-application`}>{t('audio.chatApp')}</label>
          <input
            id={`${idPrefix}-chat-application`}
            list={`${idPrefix}-audio-applications`}
            placeholder={windows ? t('audio.chatPlaceholderWin') : t('audio.chatPlaceholder')}
            value={selected ?? ''}
            aria-invalid={chatInvalid}
            onChange={(e) => onManualChange(e.target.value || null)}
            onBlur={() => onManualBlur(selected?.trim() || null)}
          />
          <datalist id={`${idPrefix}-audio-applications`}>{datalistExecutables.map((exe) => <option key={exe} value={exe} />)}</datalist>
        </div>
      </details>
    </div>
  );
}
