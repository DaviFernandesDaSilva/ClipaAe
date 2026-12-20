import { usePlatform } from '../platform';
import { useEffect, useMemo, useState } from 'react';
import {
  Check,
  ClipboardCopy,
  Film,
  FolderOpen,
  Gamepad2,
  Layers,
  LayoutGrid,
  List,
  ListChecks,
  Play,
  Plus,
  Search,
  Star,
  Trash2,
  Video,
  X,
} from 'lucide-react';
import {
  dateGroupLabel,
  formatBytes,
  formatDuration,
  formatRelativeAge,
  mediaUrl,
} from '../api';
import type { ClipRecord, SortOrder } from '../types';
import { prettyGameName } from '../prettyGameName';
import { iconForGameLabel } from '../gameIcons';
import { useT } from '../i18n';

/** Sidebar labels come from clip records: pretty names, or a raw exe
 *  for older clips. Normalise for display without touching the filter
 *  value itself. */
function displayGameName(game: string): string {
  if (/\.exe$/i.test(game)) return prettyGameName(game);
  return game.charAt(0).toUpperCase() + game.slice(1);
}

const SIDEBAR_MESSAGE_DISMISSED_KEY = 'clipaae.sidebarMessageDismissed';
const LEGACY_SIDEBAR_MESSAGE_DISMISSED_KEY = 'encore.sidebarMessageDismissed';

function isSidebarMessageDismissed(): boolean {
  try {
    return (localStorage.getItem(SIDEBAR_MESSAGE_DISMISSED_KEY)
      ?? localStorage.getItem(LEGACY_SIDEBAR_MESSAGE_DISMISSED_KEY)) === 'true';
  } catch {
    return false;
  }
}

interface LibraryViewProps {
  clips: ClipRecord[];
  allGames: string[];
  gameIcons?: Record<string, string>;
  loading: boolean;
  loadError?: string | null;
  onRetryLoad?: () => void;
  search: string;
  gameFilter: string | null;
  favoritesOnly: boolean;
  sortOrder: SortOrder;
  hotkey: string;
  clipsDir: string;
  onSearchChange: (s: string) => void;
  onGameFilterChange: (g: string | null) => void;
  onFavoritesOnlyChange: (f: boolean) => void;
  onSortOrderChange: (s: SortOrder) => void;
  onOpenClip: (clip: ClipRecord) => void;
  onClipSeen: (clip: ClipRecord) => void;
  onToggleFavorite: (clip: ClipRecord) => void;
  onCopyClip: (clip: ClipRecord) => Promise<boolean>;
  onRevealClip: (clip: ClipRecord) => void;
  onDeleteClip: (clip: ClipRecord) => void;
  onDeleteClips: (clips: ClipRecord[]) => Promise<void>;
  onCreateMontage: (selected: ClipRecord[]) => void;
}

export function LibraryView({
  clips,
  allGames,
  gameIcons,
  loading,
  loadError,
  onRetryLoad,
  search,
  gameFilter,
  favoritesOnly,
  sortOrder,
  hotkey,
  clipsDir,
  onSearchChange,
  onGameFilterChange,
  onFavoritesOnlyChange,
  onSortOrderChange,
  onOpenClip,
  onClipSeen,
  onToggleFavorite,
  onCopyClip,
  onRevealClip,
  onDeleteClip,
  onDeleteClips,
  onCreateMontage,
}: LibraryViewProps) {
  const platform = usePlatform();
  const t = useT();
  const [messageDismissed, setMessageDismissed] = useState(isSidebarMessageDismissed);
  const [viewMode, setViewMode] = useState<'grid' | 'list'>('grid');
  const [selectionMode, setSelectionMode] = useState(false);
  const [selectedClips, setSelectedClips] = useState<ClipRecord[]>([]);
  const [confirmBulkDelete, setConfirmBulkDelete] = useState(false);
  const [deletingBulk, setDeletingBulk] = useState(false);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [copyingId, setCopyingId] = useState<string | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const filtered = Boolean(search || gameFilter || favoritesOnly);
  const newCount = clips.filter((clip) => !clip.seen).length;

  const dismissSidebarMessage = () => {
    setMessageDismissed(true);
    try {
      localStorage.setItem(SIDEBAR_MESSAGE_DISMISSED_KEY, 'true');
    } catch {
      // Keep dismissal usable when persistent storage is unavailable.
    }
  };

  const groups = useMemo(() => {
    if (sortOrder === 'Longest')
      return clips.length
        ? [{ label: t('library.longestFirst'), items: clips }]
        : [];
    if (sortOrder === 'FavoritesFirst')
      return [
        { label: t('library.favorites'), items: clips.filter((c) => c.favorite) },
        { label: t('library.otherReplays'), items: clips.filter((c) => !c.favorite) },
      ].filter((g) => g.items.length);
    const map = new Map<string, ClipRecord[]>();
    for (const clip of clips) {
      const label = `${dateGroupLabel(clip.created_at)} · ${clip.game}`;
      const group = map.get(label);
      if (group) group.push(clip);
      else map.set(label, [clip]);
    }
    return Array.from(map, ([label, items]) => ({ label, items }));
  }, [clips, sortOrder, t]);

  const resetFilters = () => {
    onSearchChange('');
    onGameFilterChange(null);
    onFavoritesOnlyChange(false);
  };
  const enterSelection = () => {
    setSelectionMode(true);
    setSelectedClips([]);
    setConfirmBulkDelete(false);
  };
  const exitSelection = () => {
    setSelectionMode(false);
    setSelectedClips([]);
    setConfirmBulkDelete(false);
  };
  const visibleClips = useMemo(
    () => groups.flatMap((group) => group.items),
    [groups],
  );
  const allVisibleSelected =
    visibleClips.length > 0 && selectedClips.length === visibleClips.length;
  const deleteSelected = async () => {
    setDeletingBulk(true);
    try {
      await onDeleteClips(selectedClips);
      exitSelection();
    } finally {
      setDeletingBulk(false);
    }
  };
  useEffect(() => {
    if (!selectionMode) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || deletingBulk) return;
      if (confirmBulkDelete) setConfirmBulkDelete(false);
      else exitSelection();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [selectionMode, confirmBulkDelete, deletingBulk]);
  const openClip = (clip: ClipRecord) => {
    // Any click on the card counts as having seen the clip.
    onClipSeen(clip);
    if (selectionMode)
      setSelectedClips((selected) =>
        selected.some((item) => item.id === clip.id)
          ? selected.filter((item) => item.id !== clip.id)
          : [...selected, clip],
      );
    else onOpenClip(clip);
  };
  const copyClip = async (clip: ClipRecord) => {
    setCopyingId(clip.id);
    setCopiedId(null);
    try {
      if (await onCopyClip(clip)) {
        setCopiedId(clip.id);
        window.setTimeout(
          () => setCopiedId((id) => (id === clip.id ? null : id)),
          1800,
        );
      }
    } finally {
      setCopyingId(null);
    }
  };
  const renderActions = (clip: ClipRecord) =>
    selectionMode ? null : (
    <div className="clip-actions">
      <button
        className={`btn-chip ${copiedId === clip.id ? 'copied' : ''}`}
        disabled={copyingId !== null}
        onClick={() => copyClip(clip)}
        title={t('library.copyClipTitle')}
      >
        {copiedId === clip.id ? (
          <Check size={14} />
        ) : (
          <ClipboardCopy size={14} />
        )}
        <span>{copyingId === clip.id ? t('library.preparing') : copiedId === clip.id ? t('library.copied') : t('library.copy')}</span>
      </button>
      <button
        className="btn-chip"
        onClick={() => onRevealClip(clip)}
        title={t('library.showInFolder')}
        aria-label={t('library.showClipInFolder', { title: clip.title })}
      >
        <FolderOpen size={14} />
      </button>
      {confirmDeleteId === clip.id ? (
        <>
          <button
            className="btn-danger btn-compact"
            onClick={() => {
              setConfirmDeleteId(null);
              setSelectedClips((selected) =>
                selected.filter((item) => item.id !== clip.id),
              );
              onDeleteClip(clip);
            }}
          >
            {t('library.deleteConfirm')}
          </button>
          <button
            className="btn-chip"
            onClick={() => setConfirmDeleteId(null)}
            aria-label={t('library.cancelDeletion')}
          >
            <X size={14} />
          </button>
        </>
      ) : (
        <button
          className="btn-chip"
          onClick={() => setConfirmDeleteId(clip.id)}
          title={t('library.deleteClip')}
          aria-label={t('library.deleteClipNamed', { title: clip.title })}
        >
          <Trash2 size={14} />
        </button>
      )}
    </div>
  );

  return (
    <main className="library-main">
      <aside className="library-sidebar" aria-label={t('library.navigation')}>
        <div className="sidebar-title">{t('library.yourLibrary')}</div>
        <nav className="library-nav" aria-label={t('library.collections')}>
          <button
            className={`nav-item ${!favoritesOnly && !gameFilter ? 'active' : ''}`}
            onClick={resetFilters}
            aria-pressed={!favoritesOnly && !gameFilter}
          >
            <Film size={17} /> {t('library.allReplays')}
            {newCount > 0 && (
              <span className="nav-new-count" aria-label={t('library.newCount', { count: newCount })}>
                {newCount}
              </span>
            )}
          </button>
          <button
            className={`nav-item ${favoritesOnly ? 'active' : ''}`}
            onClick={() => {
              onFavoritesOnlyChange(!favoritesOnly);
              onGameFilterChange(null);
            }}
            aria-pressed={favoritesOnly}
          >
            <Star size={17} /> {t('library.favorites')}
          </button>
        </nav>
        <div className="sidebar-games">
          <div className="sidebar-label">{t('library.games')}</div>
          {allGames.length ? (
            allGames.map((game) => {
              const label = displayGameName(game);
              // Icons are cached by exe; sidebar labels are display
              // names, so match through the normalised exe key and
              // the pretty name (see gameIcons.ts).
              const icon = iconForGameLabel(gameIcons, game);
              return (
              <button
                key={game}
                className={`nav-item game-nav ${gameFilter === game ? 'active' : ''}`}
                onClick={() =>
                  onGameFilterChange(gameFilter === game ? null : game)
                }
                aria-pressed={gameFilter === game}
                title={label}
              >
                {icon
                  ? <img className="sidebar-game-icon" src={icon} alt="" width={20} height={20} />
                  : <Gamepad2 size={16} />}
                <span>{label}</span>
              </button>
              );
            })
          ) : (
            <p className="sidebar-hint">
              {t('library.gamesHint')}
            </p>
          )}
        </div>
        <div className="sidebar-bottom">
          {!messageDismissed && <div className="sidebar-message">
            <button
              className="sidebar-message-dismiss"
              onClick={dismissSidebarMessage}
              aria-label={t('library.dismissMessage')}
              title={t('library.hideMessage')}
            >
              <X size={15} />
            </button>
            <span className="sidebar-replay-mark" aria-hidden="true">
              ↶
            </span>
            <p>
              {t('library.sidebarMessageLine1')}
              <br />
              {t('library.sidebarMessageLine2')}
            </p>
          </div>}
          <div className="storage-note" title={clipsDir}>
            <FolderOpen size={14} />
            <span>{t('library.savedOnDevice')}</span>
          </div>
        </div>
      </aside>

      <div className="library-content">
        <div className="library-heading">
          <div>
            <h1>
              {favoritesOnly
                ? t('library.yourFavorites')
                : gameFilter
                  ? t('library.gameReplays', { game: gameFilter })
                  : t('library.yourReplays')}
            </h1>
            <p>
              {t(clips.length === 1 ? 'library.momentCountOne' : 'library.momentCountMany', { count: clips.length })}{' '}
              {filtered ? t('library.inThisView') : t('library.worthAnotherWatch')}.
            </p>
          </div>
          {selectionMode ? (
            <button className="btn-secondary" onClick={exitSelection} aria-pressed={true}>
              <X size={16} />
              {t('library.cancelSelection')}
            </button>
          ) : (
            <div className="library-heading-actions">
              <button className="btn-secondary" onClick={enterSelection}>
                <Trash2 size={16} />
                {t('library.selectMode')}
              </button>
              <button className="btn-primary" onClick={enterSelection}>
                <Layers size={16} />
                {t('library.createMontage')}
              </button>
            </div>
          )}
        </div>
        <div className="library-toolbar">
          <div className="search-box">
            <Search size={16} />
            <input
              type="search"
              placeholder={t('library.searchPlaceholder')}
              aria-label={t('library.searchClips')}
              value={search}
              onChange={(e) => onSearchChange(e.target.value)}
            />
          </div>
          <div className="toolbar-right">
            {filtered && (
              <button className="btn-ghost btn-compact" onClick={resetFilters}>
                <X size={13} /> {t('library.clearFilters')}
              </button>
            )}
            <select
              className="toolbar-select"
              value={sortOrder}
              onChange={(e) => onSortOrderChange(e.target.value as SortOrder)}
              aria-label={t('library.sortClips')}
            >
              <option value="Newest">{t('library.sortNewest')}</option>
              <option value="Oldest">{t('library.sortOldest')}</option>
              <option value="Longest">{t('library.sortLongest')}</option>
              <option value="FavoritesFirst">{t('library.sortFavorites')}</option>
            </select>
            <div
              className="mode-switch view-switch"
              role="group"
              aria-label={t('library.viewLabel')}
            >
              <button
                className={viewMode === 'grid' ? 'active' : ''}
                onClick={() => setViewMode('grid')}
                title={t('library.gridView')}
                aria-label={t('library.gridView')}
                aria-pressed={viewMode === 'grid'}
              >
                <LayoutGrid size={16} />
              </button>
              <button
                className={viewMode === 'list' ? 'active' : ''}
                onClick={() => setViewMode('list')}
                title={t('library.listView')}
                aria-label={t('library.listView')}
                aria-pressed={viewMode === 'list'}
              >
                <List size={16} />
              </button>
            </div>
          </div>
        </div>
        {selectionMode && (
          <div className="montage-bar">
            <div>
              <ListChecks size={17} />
              <span>
                {t('library.pickReplaysGeneric')}{' '}
                <strong>{t(selectedClips.length === 1 ? 'library.selectedCountOne' : 'library.selectedCountMany', { count: selectedClips.length })}</strong>
              </span>
            </div>
            {confirmBulkDelete ? (
              <div>
                <span>
                  {t(selectedClips.length === 1 ? 'library.deleteSelectedConfirmOne' : 'library.deleteSelectedConfirmMany', { count: selectedClips.length })}
                </span>
                <button
                  className="btn-danger btn-compact"
                  disabled={deletingBulk}
                  onClick={deleteSelected}
                >
                  <Trash2 size={14} />
                  {t('library.deleteSelectedYes')}
                </button>
                <button
                  className="btn-ghost btn-compact"
                  disabled={deletingBulk}
                  onClick={() => setConfirmBulkDelete(false)}
                >
                  {t('library.deleteSelectedNo')}
                </button>
              </div>
            ) : (
              <div>
                <button
                  className="btn-ghost btn-compact"
                  onClick={() => setSelectedClips(visibleClips)}
                  disabled={allVisibleSelected}
                >
                  {t('library.selectAll')}
                </button>
                <button
                  className="btn-ghost btn-compact"
                  onClick={() => setSelectedClips([])}
                  disabled={!selectedClips.length}
                >
                  {t('library.clear')}
                </button>
                <button
                  className="btn-danger btn-compact"
                  disabled={!selectedClips.length}
                  onClick={() => setConfirmBulkDelete(true)}
                >
                  <Trash2 size={14} />
                  {t('library.deleteSelected', { count: selectedClips.length })}
                </button>
                <button
                  className="btn-primary btn-compact"
                  disabled={selectedClips.length < 2}
                  onClick={() => onCreateMontage(selectedClips)}
                >
                  {t('library.continueWithClips', { count: selectedClips.length })}
                </button>
              </div>
            )}
          </div>
        )}
        <div className="library-scroll" aria-busy={loading}>
          {loading && !clips.length ? (
            <div className="empty-state" role="status">
              <Film size={32} />
              <h2>{t('library.findingReplays')}</h2>
              <p>{t('library.scanningFolder')}</p>
            </div>
          ) : !clips.length && loadError ? (
            <div className="empty-state" role="alert">
              <Video size={34} />
              <h2>{t('library.loadFailedTitle')}</h2>
              <p>{t('library.loadFailedHelp')}</p>
              <p className="mono">{loadError}</p>
              <button className="btn-secondary" onClick={onRetryLoad}>
                {t('common.retry')}
              </button>
            </div>
          ) : !clips.length ? (
            <div className="empty-state">
              {filtered ? <Search size={34} /> : <Video size={34} />}
              <h2>
                {filtered
                  ? t('library.noMatching')
                  : t('library.nextGreatPlay')}
              </h2>
              <p>
                {filtered ? (
                  t('library.tryAnotherSearch')
                ) : !platform.recording ? (
                  t('library.chooseFolderHint')
                ) : (
                  <>
                    {t('library.pressBefore')} <kbd>{hotkey}</kbd> {t('library.pressAfter')}
                  </>
                )}
              </p>
              {filtered ? (
                <button className="btn-secondary" onClick={resetFilters}>
                  {t('library.clearFilters')}
                </button>
              ) : (
                <span className="empty-path" title={clipsDir}>
                  {clipsDir}
                </span>
              )}
            </div>
          ) : (
            groups.map((group) => (
              <section
                className="clip-group"
                key={group.label}
                aria-label={group.label}
              >
                <div className="clip-group-header">
                  <h2>{group.label}</h2>
                  <span className="clip-group-count">{group.items.length}</span>
                </div>
                <div
                  className={viewMode === 'grid' ? 'clips-grid' : 'clips-list'}
                >
                  {group.items.map((clip) => {
                    const pickIndex = selectedClips.findIndex(
                      (item) => item.id === clip.id,
                    );
                    const selected = pickIndex !== -1;
                    return (
                      <article
                        key={clip.id}
                        className={`${viewMode === 'grid' ? 'clip-card' : 'clip-row'} ${selected ? 'selected' : ''}`}
                      >
                        <div className="clip-thumb-wrap">
                          {clip.thumb_path ? (
                            <img
                              className="clip-thumb"
                              src={mediaUrl(clip.thumb_path)}
                              alt=""
                              loading="lazy"
                            />
                          ) : (
                            <div className="clip-thumb-fallback">
                              <Film size={30} />
                            </div>
                          )}
                          <button
                            className="clip-open"
                            onClick={() => openClip(clip)}
                            aria-label={
                              selectionMode
                                ? t(selected ? 'library.deselectClip' : 'library.selectClip', { title: clip.title })
                                : t('library.openClip', { title: clip.title })
                            }
                            aria-pressed={selectionMode ? selected : undefined}
                          >
                            <span className="thumb-hover-play">
                              <span className="play-circle">
                                {selectionMode ? (
                                  selected ? (
                                    <Check size={22} />
                                  ) : (
                                    <Plus size={22} />
                                  )
                                ) : (
                                  <Play size={22} fill="currentColor" />
                                )}
                              </span>
                            </span>
                          </button>
                          <div className="thumb-top-left">
                            {selectionMode ? (
                              <span
                                className={`montage-order-badge ${selected ? 'picked' : ''}`}
                              >
                                {selected ? pickIndex + 1 : '+'}
                              </span>
                            ) : (
                              <span className="track-badge">
                                {clip.height > 0 ? `${clip.height}p` : t('library.video')}
                                <span>{t(clip.audio_tracks === 1 ? 'library.audioTracksOne' : 'library.audioTracksMany', { count: clip.audio_tracks })}</span>
                              </span>
                            )}
                          </div>
                          <button
                            className={`fav-btn ${clip.favorite ? 'is-fav' : ''}`}
                            aria-label={t(clip.favorite ? 'library.unfavoriteClip' : 'library.favoriteClip', { title: clip.title })}
                            aria-pressed={clip.favorite}
                            onClick={() => onToggleFavorite(clip)}
                          >
                            <Star
                              size={15}
                              fill={clip.favorite ? 'currentColor' : 'none'}
                            />
                          </button>
                          {!clip.seen && (
                            <span className="new-clip-badge">{t('library.newBadge')}</span>
                          )}
                          <span className="duration-badge">
                            {formatDuration(clip.duration_ms)}
                          </span>
                        </div>
                        <div className="clip-body">
                          <div className="clip-title-row">
                            <button
                              className="clip-title"
                              onClick={() => openClip(clip)}
                              title={clip.title}
                            >
                              {clip.title}
                            </button>
                            {clip.tag && (
                              <span className="clip-tag">{clip.tag}</span>
                            )}
                          </div>
                          <div className="clip-meta-row">
                            <span>
                              {formatRelativeAge(clip.created_at)} ·{' '}
                              {formatBytes(clip.size_bytes)}
                            </span>
                            {renderActions(clip)}
                          </div>
                        </div>
                      </article>
                    );
                  })}
                </div>
              </section>
            ))
          )}
        </div>
        <footer className="library-footer">
          <span>{t('library.footerSlogan')}</span>
          <span>
            {platform.recording ? <>{t('library.saveAMoment')} <kbd>{hotkey}</kbd></> : t('library.previewOnly')}
          </span>
        </footer>
      </div>
    </main>
  );
}
